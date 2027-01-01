use std::{
	collections::{HashMap, HashSet},
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::{Duration, Instant},
};

use serde_json::Value;

use crate::{
	domain::{
		ApiError, ContextUsage, ErrorCode, EventKind, HistoryEntry, MASKED_TOOL_STUB_PREFIX,
		MaskedToolRef, Message, MessageRole, ModelRequest, Result, masked_tool_stub, unique_id,
	},
	engine::SessionActor,
	hooks::PreCompactEvent,
	ports::{
		ArtifactMeta, COMPACTION_SUMMARY_PREFIX, CancelSignal, ModelGateway, estimate_message_tokens,
		estimate_text_tokens,
	},
	todo::format_todo_summary,
};

/// Default compaction trigger percent (`EngineConfig` override wins).
/// 85% = leave the OMP TS 15%-of-window reserve
/// (`effectiveReserveTokens`, compaction.ts:307-308).
pub const COMPACTION_THRESHOLD_PERCENT: u32 = 85;
/// Default kept-tail estimate across a compaction (OMP TS
/// `keepRecentTokens: 20000`, compaction.ts:214).
pub const COMPACTION_KEEP_RECENT_TOKENS: u64 = 20_000;
/// Cap on the serialized dropped prefix sent to the summarizer
/// (chars/4 ≈ 65k tokens worst case). Local guard only, no TS bound.
const MAX_COMPACTION_INPUT_CHARS: usize = 256 * 1024;
/// Dedicated compaction summarization prompt (OMP TS
/// `prompts/compaction-summary.md` + `SUMMARIZATION_SYSTEM_PROMPT`,
/// compaction.ts:847-930 `generateSummary`, narrowed to one call with a
/// structured goals/decisions/files/next-steps shape).
const COMPACTION_SYSTEM_PROMPT: &str =
	"You summarize coding-agent conversations so the agent can continue with only your summary \
	 plus recent messages. Be faithful: never invent goals, decisions, files, or results that are \
	 not in the conversation. Write a compact structured summary with exactly these sections:\n## \
	 Goals\n## Decisions\n## Files and commands\n## Current state\n## Next steps\nInclude concrete \
	 file paths, identifiers, and error messages where they matter. Omit pleasantries and verbatim \
	 tool output unless a specific value must be preserved.";
/// Fallback model window used only until a real one is known (the
/// gateway's learned windows or `models.list`): 128k is the legacy
/// `DEFAULT_CONTEXT_FALLBACK` (`crates/aragent/src/catalog.rs`), so a
/// turn that streams before any `models.list` RPC populated the cache
/// can still trigger compaction instead of never compacting.
const FALLBACK_CONTEXT_WINDOW_TOKENS: u64 = 128_000;
/// Silence after a failed summarizer call (error or empty reply):
/// without it every step boundary retries the same failing call
/// against the same over-threshold history.
const COMPACTION_ERROR_COOLDOWN: Duration = Duration::from_secs(60);
/// `ContextOverflow` retries: halve the conversation input (fresh
/// tail kept) and retry at most this many times after the first call.
const COMPACTION_OVERFLOW_RETRIES: u32 = 2;
/// Marker prefixed when the head of the summarizer input was dropped
/// to fit [`MAX_COMPACTION_INPUT_CHARS`] (the fresh tail is kept).
const COMPACTION_TRUNCATED_MARKER: &str = "[earlier conversation truncated for summarization]\n";
/// Minimum share of the pre-mask context a `ContextMasked` event must save
/// when masking does not by itself bring the context below the trigger;
/// otherwise the compaction skips the shake and goes straight to summary
/// (avoids breaking the KV prefix twice for negligible gain).
const COMPACTION_SHAKE_MIN_SAVINGS_PERCENT: u64 = 10;

/// Planned masked tool result before spilling: history index, call id,
/// original token estimate, and the bytes that will be spilled.
struct MaskCandidate {
	index:           usize,
	call_id:         String,
	/// Journal seq of the tool-result entry (stable across the
	/// sanitize-rename of duplicate call ids; folds match on it).
	tool_seq:        u64,
	original_bytes:  u64,
	original_tokens: u64,
	saved_tokens:    u64,
}

/// `usable_input_cap` headroom helper: reserve `headroom_percent` of
/// `input_limit` (in addition to the output reserve) so a request that
/// triggers compaction leaves enough window for the provider reply and the
/// summarizer/system prompt (HTTP 413 headroom guard).
fn headroom_usable_cap(input_limit: u64, reserve: u64, headroom_percent: u32) -> u64 {
	let headroom = input_limit.saturating_mul(u64::from(headroom_percent.min(100))) / 100;
	input_limit.saturating_sub(headroom).saturating_sub(reserve)
}

/// Whether `tokens` is below the compaction trigger (neither the percent
/// threshold nor the headroom-adjusted input cap is reached).
fn below_compaction_trigger(
	tokens: u64,
	window: u64,
	threshold_percent: u32,
	usable_cap: Option<u64>,
) -> bool {
	let percent_hit =
		tokens.saturating_mul(100) >= u64::from(threshold_percent).saturating_mul(window);
	let usable_hit = usable_cap.is_some_and(|cap| tokens >= cap);
	!percent_hit && !usable_hit
}

/// Whether masking saved at least the minimum economy share (10%) of the
/// pre-mask context. Zero-token contexts require any positive saving.
fn mask_economy_sufficient(tokens_before: u64, tokens_after: u64) -> bool {
	let saved = tokens_before.saturating_sub(tokens_after);
	if tokens_before == 0 {
		return saved > 0;
	}
	saved.saturating_mul(100) >= tokens_before.saturating_mul(COMPACTION_SHAKE_MIN_SAVINGS_PERCENT)
}

/// Convert a local `bytes / 4` token saving into provider token units
/// without letting a multibyte-heavy estimate overshoot the provider's
/// own context count: when the local context estimate exceeds the
/// provider-reported `provider_before`, scale the saving proportionally
/// to that estimate; otherwise the local estimate is conservative and
/// the raw saving is used. Never exceeds `provider_before`.
fn proportional_provider_savings(
	provider_before: u64,
	estimated_before: u64,
	estimated_saved: u64,
) -> u64 {
	if provider_before == 0 || estimated_before == 0 || estimated_saved == 0 {
		return 0;
	}
	let scaled = if estimated_before <= provider_before {
		estimated_saved
	} else {
		let scaled = u128::from(provider_before).saturating_mul(u128::from(estimated_saved))
			/ u128::from(estimated_before);
		u64::try_from(scaled).unwrap_or(u64::MAX)
	};
	scaled.min(provider_before)
}

/// Progress guard: compaction counts as progress only when it shrinks the
/// context below `percent` of its pre-compaction size.
fn compaction_made_progress(tokens_before: u64, tokens_after: u64, percent: u32) -> bool {
	tokens_before == 0
		|| tokens_after.saturating_mul(100)
			< tokens_before.saturating_mul(u64::from(percent.min(100)))
}

/// Character budget for the summarizer conversation after reserving the
/// configured 413 headroom, the summary output cap, and the fixed prompt
/// framing (system prompt + retained summary/todo blocks). Used on the
/// overflow retry so the retried request leaves real headroom.
fn http413_conversation_char_cap(
	window: u64,
	headroom_percent: u32,
	output_tokens: u64,
	fixed_prompt_tokens: u64,
) -> usize {
	let headroom = window.saturating_mul(u64::from(headroom_percent.min(100))) / 100;
	let budget_tokens = window
		.saturating_sub(headroom)
		.saturating_sub(output_tokens)
		.saturating_sub(fixed_prompt_tokens);
	usize::try_from(budget_tokens.saturating_mul(4)).unwrap_or(usize::MAX)
}

/// Collects distinct `artifact://<id>` references present in the dropped
/// prefix so the summary tail keeps an index of still-resolvable artifacts
/// after the masked stubs are folded away.
fn artifact_refs_in_entries<'a>(entries: impl Iterator<Item = &'a HistoryEntry>) -> Vec<String> {
	let mut refs = Vec::new();
	for entry in entries {
		let text = &entry.message.text;
		let mut rest = text.as_str();
		while let Some(position) = rest.find("artifact://") {
			let after = &rest[position + "artifact://".len()..];
			let end = after
				.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
				.unwrap_or(after.len());
			if end > 0 {
				let reference = format!("artifact://{}", &after[..end]);
				if !refs.contains(&reference) {
					refs.push(reference);
				}
			}
			rest = &after[end..];
			if rest.is_empty() {
				break;
			}
		}
	}
	refs
}

/// Selects heavy old tool results in the dropped prefix eligible for
/// masking: seq at or before `masked_until_seq`, estimated tokens strictly
/// above `min_tokens`, not already masked, and not `skill://`/`ask`/`todo`
/// output. Pure (no store I/O): the caller spills only approved candidates.
fn plan_mask_candidates(
	history: &[HistoryEntry],
	cut_idx: usize,
	min_tokens: u64,
) -> Vec<MaskCandidate> {
	// Pair results with calls sanitize-style: pending calls come
	// from the most recent assistant row and are consumed in order,
	// so duplicate call ids across turns pair with their own call
	// (a global id map would apply ask/todo/skill skips wrongly).
	let mut pending: Vec<&crate::domain::ToolCall> = Vec::new();
	let mut planned = Vec::new();
	for (index, entry) in history[..cut_idx].iter().enumerate() {
		let message = &entry.message;
		if message.role == MessageRole::Assistant {
			pending = message.tool_calls.iter().collect();
			continue;
		}
		if message.role != MessageRole::Tool || message.text.starts_with(MASKED_TOOL_STUB_PREFIX) {
			continue;
		}
		let Some(call_id) = message.tool_call_id.as_deref() else {
			continue;
		};
		let paired = pending
			.iter()
			.position(|call| call.id == call_id)
			.map(|pos| pending.remove(pos));
		let original_tokens = estimate_message_tokens(message);
		if original_tokens <= min_tokens {
			continue;
		}
		if let Some(call) = paired
			&& (matches!(call.name.as_str(), "ask" | "todo" | "skill")
				|| call.arguments.to_string().contains("skill://"))
		{
			continue;
		}
		let stub = masked_tool_stub("0", u64::try_from(message.text.len()).unwrap_or(u64::MAX));
		let stub_tokens = estimate_message_tokens(&Message::tool(call_id, stub));
		let saved_tokens = original_tokens.saturating_sub(stub_tokens);
		if saved_tokens == 0 {
			continue;
		}
		planned.push(MaskCandidate {
			index,
			call_id: call_id.to_string(),
			tool_seq: entry.seq,
			original_bytes: u64::try_from(message.text.len()).unwrap_or(u64::MAX),
			original_tokens,
			saved_tokens,
		});
	}
	planned
}

/// Send-safe RAII single-flight guard for compaction: acquiring sets
/// the shared `Arc<AtomicBool>`, dropping (any return path) resets it.
pub(crate) struct CompactionGuard {
	flag: Arc<AtomicBool>,
}

impl CompactionGuard {
	fn acquire(flag: Arc<AtomicBool>) -> Option<Self> {
		if flag.swap(true, Ordering::AcqRel) {
			None
		} else {
			Some(Self { flag })
		}
	}
}

impl Drop for CompactionGuard {
	fn drop(&mut self) {
		self.flag.store(false, Ordering::Release);
	}
}

/// Char-boundary-safe suffix of `text` of at most `max_bytes` bytes.
fn tail_suffix(text: &str, max_bytes: usize) -> &str {
	let mut start = text.len().saturating_sub(max_bytes);
	while start < text.len() && !text.is_char_boundary(start) {
		start += 1;
	}
	&text[start..]
}

/// Joins `chunks` dropping from the HEAD until the result fits
/// `max_chars` (bytes), preserving the fresh tail; returns the
/// joined text and whether anything was dropped (a clear marker is
/// prefixed in that case, counted against the budget).
fn truncate_from_head(chunks: &[String], max_chars: usize) -> (String, bool) {
	let total: usize = chunks.iter().map(|chunk| chunk.len()).sum();
	if total <= max_chars {
		return (chunks.concat(), false);
	}
	let budget = max_chars.saturating_sub(COMPACTION_TRUNCATED_MARKER.len());
	let mut parts: Vec<&str> = Vec::new();
	let mut used = 0usize;
	for chunk in chunks.iter().rev() {
		if used + chunk.len() <= budget {
			parts.push(chunk);
			used += chunk.len();
		} else {
			let remaining = budget - used;
			if remaining > 0 {
				parts.push(tail_suffix(chunk, remaining));
			}
			break;
		}
	}
	parts.reverse();
	(format!("{COMPACTION_TRUNCATED_MARKER}{}", parts.concat()), true)
}

/// Builds the summarizer user prompt from the (raw) previous summary,
/// the conversation text, and the non-empty todo summary when present,
/// escaping closing fences so recovered content cannot terminate the
/// fenced blocks early.
fn build_compaction_user_prompt(
	previous_summary: Option<&str>,
	conversation: &str,
	todo_summary: Option<&str>,
) -> String {
	let conversation = conversation.replace("</conversation>", "<\\/conversation>");
	let mut user_prompt = String::new();
	if let Some(previous) = previous_summary {
		let previous = previous.replace("</previous-summary>", "<\\/previous-summary>");
		user_prompt.push_str(&format!(
			"<previous-summary>\n{previous}\n</previous-summary>\n\nUpdate that summary with the new \
			 conversation below: merge, do not nest headings.\n\n"
		));
	}
	if let Some(todo) = todo_summary {
		let todo = todo.replace("</todo-summary>", "<\\/todo-summary>");
		user_prompt.push_str(&format!(
			"<todo-summary>\n{todo}\n</todo-summary>\n\nPreserve this current todo state in the \
			 summary and keep Next steps consistent with it.\n\n"
		));
	}
	user_prompt.push_str(&format!(
		"<conversation>\n{conversation}\n</conversation>\n\nWrite the structured summary now (Goals \
		 / Decisions / Files and commands / Current state / Next steps)."
	));
	user_prompt
}

/// Walks back over per-message estimates to the first boundary at or
/// past `keep_recent` tokens. A user boundary is a turn boundary
/// (assistant + tool results never split); with `assistant_too` an
/// assistant row also qualifies — its tool results follow it inside
/// the kept tail, so pairing survives, only its prompting user row is
/// folded into the summary.
fn find_compaction_cut(
	history: &[HistoryEntry],
	keep_recent: u64,
	assistant_too: bool,
) -> Option<(usize, u64)> {
	let mut acc = 0u64;
	for idx in (0..history.len()).rev() {
		acc = acc.saturating_add(estimate_message_tokens(&history[idx].message));
		let boundary = history[idx].message.role == MessageRole::User
			|| (assistant_too && history[idx].message.role == MessageRole::Assistant);
		if acc >= keep_recent && boundary && idx > 0 {
			return Some((idx, acc));
		}
	}
	None
}

/// Marker replacing superseded `read` results in summarizer input
/// (omp-ts `pruning.ts` `SUPERSEDED_NOTICE`, MIT — see
/// THIRD-PARTY-NOTICES.txt). Projection-only: the journal and the
/// in-memory history are never rewritten by the pre-pass.
const SUPERSEDED_READ_MARKER: &str = "[Superseded by a newer read of this file]";

fn read_supersede_key(arguments: &Value) -> Option<String> {
	let path = arguments.get("path")?.as_str()?.trim();
	let path = path.strip_prefix("./").unwrap_or(path);
	// offset/limit are numeric in the read schema (integral floats
	// accepted by the tool's own parsers); parse them the same way so
	// distinct slices never share a key.
	let offset = crate::args::optional_i64(arguments, "offset")
		.ok()
		.flatten()
		.map_or_else(String::new, |value| value.to_string());
	let limit = crate::args::optional_usize(arguments, "limit")
		.ok()
		.flatten()
		.map_or_else(String::new, |value| value.to_string());
	let summarize = arguments
		.get("summarize")
		.and_then(Value::as_bool)
		.unwrap_or(false);
	Some(format!("{path}\u{1f}{offset}\u{1f}{limit}\u{1f}{summarize}"))
}

fn is_failed_tool_text(text: &str) -> bool {
	text.starts_with("Error (") || text == "Tool failed"
}

/// Indexes (into `prefix`) of `read` tool results superseded by a
/// newer read of the same normalized target, walking newest→oldest
/// (omp-ts `pruning.ts` `collectSupersededResults`, MIT, narrowed to
/// read results): the newest result per key always survives; an
/// older result is superseded when a newer same-key success exists,
/// and an older failure additionally when a newer failure exists
/// (a newer failure alone never hides an older success).
pub(crate) fn superseded_read_results(prefix: &[HistoryEntry]) -> HashSet<usize> {
	// Pair results to calls in one forward scan: call ids may repeat
	// across turns, so a global id→key map built upfront would
	// mis-pair an early result with a later call's key. Keys are
	// recorded per result index at visit time instead.
	let mut pending: HashMap<&str, Option<String>> = HashMap::new();
	let mut result_keys: Vec<Option<String>> = Vec::with_capacity(prefix.len());
	for entry in prefix {
		let message = &entry.message;
		for call in &message.tool_calls {
			if call.name == "read" {
				pending.insert(call.id.as_str(), read_supersede_key(&call.arguments));
			}
		}
		let paired = if message.role == MessageRole::Tool {
			message
				.tool_call_id
				.as_deref()
				.and_then(|call_id| pending.remove(call_id))
				.flatten()
		} else {
			None
		};
		result_keys.push(paired);
	}
	let mut seen_success: HashSet<&str> = HashSet::new();
	let mut seen_failure: HashSet<&str> = HashSet::new();
	let mut superseded = HashSet::new();
	for (index, entry) in prefix.iter().enumerate().rev() {
		let message = &entry.message;
		if message.role != MessageRole::Tool {
			continue;
		}
		let Some(key) = result_keys[index].as_deref() else {
			continue;
		};
		let failed = is_failed_tool_text(&message.text);
		let is_superseded = if failed {
			seen_success.contains(key) || seen_failure.contains(key)
		} else {
			seen_success.contains(key)
		};
		if is_superseded {
			superseded.insert(index);
		}
		if failed {
			seen_failure.insert(key);
		} else {
			seen_success.insert(key);
		}
	}
	superseded
}

impl SessionActor {
	/// Automatic history compaction, run only at step boundaries (loop
	/// top before a model request and the no-tool-calls stop boundary),
	/// never while a tool batch executes. Trigger: the last assistant
	/// usage percent (`last_context`, the same computation live events
	/// and `SessionSnapshot.context` use) reaches
	/// `config.compaction_threshold_percent` (default 85; OMP TS
	/// reserves 15% of the window, `effectiveReserveTokens`
	/// compaction.ts:307-308). Retention: walk back over per-message
	/// estimates until the kept tail reaches the keep-recent budget,
	/// preferring a user boundary so a turn (assistant + its tool
	/// results) is never split, and falling back to an assistant
	/// boundary only when no user cut reaches the budget —
	/// deliberately narrower than OMP TS `findCutPoint`
	/// (compaction.ts:504-563). The dropped prefix is
	/// summarized with one dedicated model call through the existing
	/// gateway port; success journals one `session.compacted` event
	/// (the fold then replaces the prefix with the framed summary),
	/// failure/cancel/empty keeps the original history untouched and
	/// journals no summary event — but billed usage (error details on
	/// failure, response usage on empty) is still journaled as a
	/// synthetic assistant row for `turn_id`, so session folds count
	/// tokens the provider charged for the summarizer call.
	/// Single-flight via `compaction_in_flight`, set around the
	/// awaited summarize+journal call and reset unconditionally after
	/// it; after a summarizer error/empty reply a cooldown deadline
	/// on the actor suppresses retries until it expires;
	/// corrupt/read-only sessions never reach an actor, so they never
	/// compact.
	pub(crate) async fn maybe_compact_history(
		&mut self,
		model_id: &str,
		turn_id: &str,
		cancel: &CancelSignal,
		system_tokens: u64,
	) {
		let _ = self
			.compact_history(model_id, turn_id, cancel, system_tokens, false)
			.await;
	}

	/// Usable input cap for `model_id`: declared `input_limit` minus
	/// the output reserve `min(20_000, max_output_tokens)`. Resolved
	/// from the last reply's context first, then the gateway's
	/// learned maps. `None` when no positive cap is known.
	fn usable_input_cap(&self, model_id: &str, ctx: Option<&ContextUsage>) -> Option<u64> {
		let input_limit = ctx
			.and_then(|ctx| ctx.input_limit)
			.filter(|limit| *limit > 0)
			.or_else(|| {
				self
					.model
					.known_model_input_limits()
					.get(model_id)
					.copied()
					.filter(|limit| *limit > 0)
			})?;
		let max_output_tokens = ctx
			.and_then(|ctx| ctx.max_output_tokens)
			.or_else(|| {
				self
					.model
					.known_model_max_output_tokens()
					.get(model_id)
					.copied()
			})
			.unwrap_or(self.latched.compaction_max_output_tokens);
		// Reserve follows the provider split (PLAN 1.2): the
		// model's own output cap, clamped to 20k. The configured
		// `compaction_max_output_tokens` is only the fallback when
		// the model reports none — never a floor over a known cap.
		let reserve = max_output_tokens.min(20_000);
		let usable = headroom_usable_cap(
			input_limit,
			reserve,
			self.latched.compaction_http413_headroom_percent,
		);
		(usable > 0).then_some(usable)
	}

	/// Manual `session.compact`: single-flight — a second call while a
	/// compaction (automatic or manual) is in flight is rejected
	/// instead of queueing a duplicate summarizer request. Returns
	/// whether a compaction was journaled.
	pub(crate) async fn manual_compact(&mut self, model: Option<&str>) -> Result<bool> {
		if self.compaction_in_flight.load(Ordering::SeqCst) {
			return Err(ApiError::new(ErrorCode::Unavailable, "compaction already in progress"));
		}
		let model_id = model
			.map(str::trim)
			.filter(|model| !model.is_empty())
			.map(str::to_string)
			.or_else(|| {
				self
					.config
					.live_app_config()
					.compaction_fast_model
					.filter(|model| !model.trim().is_empty())
					.or_else(|| {
						self
							.config
							.fast_model
							.clone()
							.filter(|model| !model.trim().is_empty())
					})
			})
			.ok_or_else(|| {
				ApiError::invalid_request(
					"session.compact requires a model (none passed and no fast_model configured)",
				)
			})?;
		// Prefer the last real turn so billed-usage fallback rows fold
		// into it instead of minting a phantom turn; synthetic only
		// before the first turn.
		let turn_id = self.last_turn_id.clone().unwrap_or_else(|| unique_id("t"));
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
		Ok(self
			.force_compact_history(&model_id, &turn_id, &cancel, 0)
			.await)
	}

	/// One-shot reactive compaction for a `ContextOverflow` rejection:
	/// runs the same summarize+journal path as [`Self::maybe_compact_history`]
	/// but bypasses the usage-percent threshold (the provider rejected the
	/// request even when the last recorded usage sat below it). Returns `true`
	/// only when the summarized cut was journaled (history actually shrank).
	pub(crate) async fn force_compact_history(
		&mut self,
		model_id: &str,
		turn_id: &str,
		cancel: &CancelSignal,
		system_tokens: u64,
	) -> bool {
		self
			.compact_history(model_id, turn_id, cancel, system_tokens, true)
			.await
	}

	async fn compact_history(
		&mut self,
		model_id: &str,
		turn_id: &str,
		cancel: &CancelSignal,
		system_tokens: u64,
		bypass_threshold: bool,
	) -> bool {
		if self.compaction_in_flight.load(Ordering::SeqCst) {
			return false;
		}
		// The error cooldown stops the automatic loop from hammering a
		// failing summarizer; a manual/forced call is one-shot, not
		// that loop, so it bypasses the gate.
		if !bypass_threshold
			&& self
				.compaction_cooldown_until
				.is_some_and(|deadline| deadline > Instant::now())
		{
			return false;
		}
		let ctx = self.last_context.clone();
		if !bypass_threshold && ctx.is_none() {
			return false;
		}
		// Window: the last reply's window when known, else whatever
		// the gateway has already learned (a turn can stream before
		// any `models.list` RPC populated the engine cache), else the
		// legacy 128k fallback — without one of these compaction
		// could never trigger on such a turn at all.
		let window = ctx
			.as_ref()
			.and_then(|ctx| ctx.window)
			.filter(|w| *w > 0)
			.or_else(|| {
				self
					.model
					.known_model_windows()
					.get(model_id)
					.copied()
					.filter(|w| *w > 0)
			})
			.unwrap_or(FALLBACK_CONTEXT_WINDOW_TOKENS);
		// Cross-multiply instead of comparing the integer-floored
		// display percent: 84.9% of the window must still trigger an
		// 85% threshold only when it truly reaches it. Reactive
		// overflow compaction bypasses the threshold.
		if !bypass_threshold {
			let used_tokens = ctx.as_ref().map_or(0, |ctx| ctx.used_tokens);
			// Cross-multiplied percent trigger plus the headroom-adjusted
			// input_limit usable cap; bypass_threshold (reactive overflow /
			// manual) skips the gate.
			let usable_cap = self.usable_input_cap(model_id, ctx.as_ref());
			if below_compaction_trigger(
				used_tokens,
				window,
				self.latched.compaction_threshold_percent,
				usable_cap,
			) {
				return false;
			}
		}
		if self.history.len() < 2 {
			return false;
		}
		let keep_recent = self
			.latched
			.compaction_keep_recent_tokens
			.max(1)
			.min((window / 4).max(1));
		// Single-flight RAII guard: held from before the pre-compact
		// notification and cut computation through the awaited
		// summarize+journal call; its `Drop` resets the flag on every
		// return path (no manual reset to forget).
		let Some(_guard) = CompactionGuard::acquire(Arc::clone(&self.compaction_in_flight)) else {
			return false;
		};
		self
			.hooks
			.on_pre_compact(&PreCompactEvent { session_id: &self.session_id, turn_id });
		{
			let hooks = Arc::clone(&self.hooks);
			hooks
				.project_pre_compact(&self.session_id, turn_id, cancel)
				.await;
		}
		// `acc` from the finder is exactly Σ estimate(history[cut..]):
		// reused as the kept-tail tokens instead of re-estimating.
		// User boundaries win; assistant boundaries are the fallback
		// for histories with no user cut at the budget.
		let Some((cut_idx, tail_tokens)) = find_compaction_cut(&self.history, keep_recent, false)
			.or_else(|| find_compaction_cut(&self.history, keep_recent, true))
		else {
			return false;
		};
		// Anti re-trigger loop: a prefix holding only the previous
		// summary has nothing new to fold into it.
		let dropped_has_real = self.history[..cut_idx]
			.iter()
			.any(|entry| !entry.message.text.starts_with(COMPACTION_SUMMARY_PREFIX));
		if !dropped_has_real {
			return false;
		}
		let compacted_until_seq = self.history[cut_idx - 1].seq;
		let original_tokens_before = ctx.as_ref().map_or_else(
			|| {
				self
					.history
					.iter()
					.map(|entry| estimate_message_tokens(&entry.message))
					.sum::<u64>()
					.saturating_add(system_tokens)
			},
			|ctx| ctx.used_tokens,
		);
		let usable_cap = self.usable_input_cap(model_id, ctx.as_ref());
		let threshold_percent = self.latched.compaction_threshold_percent;
		let mut tokens_before = original_tokens_before;
		// Local bytes/4 estimate of the whole pre-mask context, used to
		// keep mask savings proportional to provider-reported tokens.
		let tools_tokens = self
			.roster_latch
			.as_ref()
			.map_or(0, |latch| latch.tools_tokens);
		let estimated_context_tokens = self
			.history
			.iter()
			.map(|entry| estimate_message_tokens(&entry.message))
			.fold(system_tokens, u64::saturating_add)
			.saturating_add(tools_tokens);
		// Stage 1 (`ContextMasked`): strictly at the compaction trigger, never
		// per turn. Spill heavy old tool results in the dropped prefix to
		// pinned artifacts and journal one mask event. If masking does not
		// bring the context below the trigger and saves <10%, skip the mask
		// entirely and go straight to the summary compaction (never break the
		// KV prefix twice for a negligible gain).
		if self.latched.compaction_shake_enabled {
			let candidates = plan_mask_candidates(
				&self.history,
				cut_idx,
				self.latched.compaction_shake_min_tool_tokens,
			);
			if !candidates.is_empty() {
				let planned_savings = candidates
					.iter()
					.fold(0u64, |total, candidate| total.saturating_add(candidate.saved_tokens));
				let planned_after = tokens_before.saturating_sub(proportional_provider_savings(
					tokens_before,
					estimated_context_tokens,
					planned_savings,
				));
				let reaches_below = !bypass_threshold
					&& below_compaction_trigger(planned_after, window, threshold_percent, usable_cap);
				let economy_ok = mask_economy_sufficient(tokens_before, planned_after);
				if reaches_below || economy_ok {
					let store = Arc::clone(&self.artifact_store);
					let spill_cancel = cancel.clone();
					let meta =
						ArtifactMeta { content_type: "text/plain".to_string(), pin: true };
					let mut masked_results = Vec::new();
					let mut actual_savings = 0u64;
					for candidate in &candidates {
						let text = self.history[candidate.index].message.text.clone();
						match store
							.put(&self.session_id, text.as_bytes(), &meta, spill_cancel.clone())
							.await
						{
							Ok(artifact_ref) => {
								let artifact_ref = format!("artifact://{}", artifact_ref.id);
								let stub = masked_tool_stub(&artifact_ref, candidate.original_bytes);
								let stub_tokens =
									estimate_message_tokens(&Message::tool(candidate.call_id.clone(), stub));
								actual_savings = actual_savings
									.saturating_add(candidate.original_tokens.saturating_sub(stub_tokens));
								masked_results.push(MaskedToolRef {
									call_id: candidate.call_id.clone(),
									tool_seq: candidate.tool_seq,
									artifact_ref,
									original_bytes: candidate.original_bytes,
								});
							},
							Err(error) => {
								tracing::warn!(
									ev = "compaction.mask_spill_failed",
									turn_id = %turn_id,
									call_id = %candidate.call_id,
									error = %error,
								);
							},
						}
					}
					// Re-check the economy gate on actual (post-spill)
					// savings: partial spill failures must not journal
					// a mask that saves <10% while staying above the
					// trigger (that would break the KV prefix twice).
					let actual_after =
						original_tokens_before.saturating_sub(proportional_provider_savings(
							original_tokens_before,
							estimated_context_tokens,
							actual_savings,
						));
					let actual_below = !bypass_threshold
						&& below_compaction_trigger(actual_after, window, threshold_percent, usable_cap);
					if !masked_results.is_empty()
						&& (actual_below || mask_economy_sufficient(original_tokens_before, actual_after))
					{
						let tokens_after_mask = actual_after;
						match self
							.append_event(EventKind::ContextMasked {
								masked_until_seq: compacted_until_seq,
								masked_results,
								tokens_before: original_tokens_before,
								tokens_after: tokens_after_mask,
								model: Some(model_id.to_string()),
							})
							.await
						{
							Ok(_) => {
								tokens_before = tokens_after_mask;
								tracing::info!(
									ev = "compaction.masked",
									sid = %self.session_id,
									turn_id = %turn_id,
									model = %model_id,
									masked_until_seq = compacted_until_seq,
									tokens_before = original_tokens_before,
									tokens_after = tokens_after_mask,
								);
								if !bypass_threshold
									&& below_compaction_trigger(
										tokens_after_mask,
										window,
										threshold_percent,
										usable_cap,
									) {
									return true;
								}
							},
							Err(error) => {
								tracing::warn!(
									ev = "compaction.mask_journal_failed",
									turn_id = %turn_id,
									error = %error,
								);
							},
						}
					}
				}
			}
		}
		let mut previous_summary: Option<String> = None;
		// Collect the summarizer input as chunks, then truncate from
		// the HEAD (fresh tail kept) to the cap.
		let mut chunks: Vec<String> = Vec::new();
		// KV-safe pre-pass (projection-only, inside the summarizer
		// input assembly): superseded `read` results in the dropped
		// prefix collapse to a marker; the kept tail, todo/skill
		// outputs, and the journal are untouched.
		let superseded = superseded_read_results(&self.history[..cut_idx]);
		for (index, entry) in self.history[..cut_idx].iter().enumerate() {
			let message = &entry.message;
			if superseded.contains(&index) {
				chunks.push(format!("[tool] {SUPERSEDED_READ_MARKER}\n"));
				continue;
			}
			if message.text.starts_with(COMPACTION_SUMMARY_PREFIX) {
				previous_summary = Some(Self::unwrap_summary_fence(
					message.text[COMPACTION_SUMMARY_PREFIX.len()..].trim(),
				));
				continue;
			}
			let role = match message.role {
				MessageRole::System => "system",
				MessageRole::User => "user",
				MessageRole::Assistant => "assistant",
				MessageRole::Tool => "tool",
			};
			chunks.push(format!("[{role}] {}\n", message.text));
			// Reasoning and attachment metadata survive into the
			// summary input (attachment bytes do not: the summarizer
			// is a text call, so only kind/name/size are named).
			let mut extra = String::new();
			if !message.reasoning.is_empty() {
				extra.push_str(&format!("[reasoning] {}\n", message.reasoning));
			}
			for attachment in &message.attachments {
				extra.push_str(&format!(
					"[attachment] {} {} ({} base64 chars)\n",
					attachment.kind,
					attachment.name.as_deref().unwrap_or("<unnamed>"),
					attachment.data_base64.len()
				));
			}
			if !extra.is_empty() {
				chunks.push(extra);
			}
			for call in &message.tool_calls {
				chunks.push(format!("[tool call] {} {}\n", call.name, call.arguments));
			}
		}
		let (conversation, _truncated) = truncate_from_head(&chunks, MAX_COMPACTION_INPUT_CHARS);
		tracing::info!(
			ev = "compaction.start",
			sid = %self.session_id,
			turn_id = %turn_id,
			model = %model_id,
			tokens_before = original_tokens_before,
			tokens_after_mask = tokens_before,
			tail_tokens = tail_tokens,
			cut_index = cut_idx,
			threshold_percent = self.latched.compaction_threshold_percent,
		);
		let todo_summary = {
			let phases = self
				.todo_phases
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			(!phases.is_empty() && phases.iter().any(|phase| !phase.tasks.is_empty()))
				.then(|| format_todo_summary(&phases, &[], true))
		};
		self
			.summarize_and_journal_compaction(
				model_id,
				turn_id,
				cancel,
				system_tokens,
				window,
				compacted_until_seq,
				tokens_before,
				tail_tokens,
				previous_summary,
				todo_summary,
				conversation,
			)
			.await
	}

	/// Summarizes the dropped prefix and journals the compaction (or
	/// the billed-usage fallback on failure/empty). Called with the
	/// single-flight guard held by `maybe_compact_history`, whose
	/// `Drop` resets the flag after this returns. The summarizer
	/// model is `config.fast_model` when set, else the turn model;
	/// `ContextOverflow` halves the conversation (fresh tail kept)
	/// and retries a bounded number of times. Failures stay silent
	/// (history kept, cooldown set); billed usage is still journaled.
	#[allow(clippy::too_many_arguments)]
	async fn summarize_and_journal_compaction(
		&mut self,
		model_id: &str,
		turn_id: &str,
		cancel: &CancelSignal,
		system_tokens: u64,
		window: u64,
		compacted_until_seq: u64,
		tokens_before: u64,
		tail_tokens: u64,
		previous_summary: Option<String>,
		todo_summary: Option<String>,
		conversation: String,
	) -> bool {
		let live = self.config.live_app_config();
		let summarizer_model = live
			.compaction_fast_model
			.filter(|model| !model.is_empty())
			.or_else(|| {
				self
					.config
					.fast_model
					.clone()
					.filter(|model| !model.is_empty())
			})
			.unwrap_or_else(|| model_id.to_string());
		let compaction_output_tokens = self.latched.compaction_max_output_tokens.max(1);
		let mut conversation = conversation;
		let mut retries_left = COMPACTION_OVERFLOW_RETRIES;
		let (mut summary, compaction_usage) = loop {
			let user_prompt = build_compaction_user_prompt(
				previous_summary.as_deref(),
				&conversation,
				todo_summary.as_deref(),
			);
			let request = ModelRequest {
				model:               summarizer_model.clone(),
				system_messages:     Vec::new(),
				messages:            Arc::new(vec![
					Message::system(COMPACTION_SYSTEM_PROMPT),
					Message::user(user_prompt),
				]),
				first_user_override: None,
				tools:               Arc::default(),
				roster_fingerprint:  0,
				thinking_level:      None,
				max_output_tokens:   Some(compaction_output_tokens),
			};
			match self.model.complete_oneshot(request, cancel.clone()).await {
				Ok(response) => break (response.text.trim().to_string(), response.usage),
				Err(error) if error.code == ErrorCode::ContextOverflow && retries_left > 0 => {
					retries_left -= 1;
					tracing::warn!(
						ev = "compaction.overflow_retry",
						turn_id = %turn_id,
						model = %summarizer_model,
						retries_left = retries_left,
					);
					// 413 headroom guard: on a ContextOverflow/413 retry leave
					// the configured share of the window free for the
					// summarizer reply, its system prompt, and prompt framing.
					let halved = tail_suffix(&conversation, conversation.len() / 2).to_string();
					let fixed_prompt = build_compaction_user_prompt(
						previous_summary.as_deref(),
						"",
						todo_summary.as_deref(),
					);
					let fixed_prompt_tokens = estimate_text_tokens(&fixed_prompt)
						.saturating_add(estimate_text_tokens(COMPACTION_SYSTEM_PROMPT))
						.saturating_add(estimate_text_tokens(&summarizer_model));
					let cap = http413_conversation_char_cap(
						window,
						self.latched.compaction_http413_headroom_percent,
						compaction_output_tokens,
						fixed_prompt_tokens,
					);
					conversation = if halved.len() > cap {
						// Degenerate cap (window below the output
						// reserve): floor at half of `halved` so the
						// retry never sends an empty conversation
						// (summary-from-nothing). Halving still
						// guarantees progress each retry.
						let floor = halved.len() / 2;
						tail_suffix(&halved, cap.max(floor)).to_string()
					} else {
						halved
					};
					continue;
				},
				Err(error) => {
					tracing::warn!(
						ev = "compaction.summarize_failed",
						turn_id = %turn_id,
						model = %summarizer_model,
						error_code = ?error.code,
					);
					if let Some(usage) = Self::usage_from_error_details(&error) {
						let _ = self
							.journal_pending_attempt_usage(turn_id, &summarizer_model, &Some(usage), "")
							.await;
					}
					self.compaction_cooldown_until = Some(Instant::now() + COMPACTION_ERROR_COOLDOWN);
					return false;
				},
			}
		};
		if summary.is_empty() {
			tracing::warn!(
				ev = "compaction.empty_summary",
				turn_id = %turn_id,
				model = %summarizer_model,
			);
			let _ = self
				.journal_pending_attempt_usage(turn_id, &summarizer_model, &compaction_usage, "")
				.await;
			self.compaction_cooldown_until = Some(Instant::now() + COMPACTION_ERROR_COOLDOWN);
			return false;
		}
		self.compaction_cooldown_until = None;
		// Surviving `artifact://` references from the dropped prefix stay
		// discoverable: index them at the tail of the journaled summary.
		let artifacts = artifact_refs_in_entries(
			self
				.history
				.iter()
				.filter(|entry| entry.seq <= compacted_until_seq),
		);
		if !artifacts.is_empty() {
			summary.push_str("\n\n[Artifacts referenced in compacted history: ");
			summary.push_str(&artifacts.join(", "));
			summary.push(']');
		}
		// `estimate_message_tokens(compaction_summary_message(&summary))`
		// without building the framed message: that message is text-only,
		// so its estimate is framed-length/4 + 1.
		let summary_chars = COMPACTION_SUMMARY_PREFIX
			.len()
			.saturating_add("\n<summary>\n".len())
			.saturating_add(summary.len())
			.saturating_add("\n</summary>".len());
		let tokens_after = u64::try_from(summary_chars / 4 + 1)
			.unwrap_or(u64::MAX)
			.saturating_add(tail_tokens)
			.saturating_add(system_tokens);
		if self
			.append_event(EventKind::ContextCompacted {
				summary,
				compacted_until_seq,
				tokens_before,
				tokens_after,
				model: Some(model_id.to_string()),
				usage: compaction_usage,
			})
			.await
			.is_ok()
		{
			tracing::info!(
				ev = "compaction.applied",
				sid = %self.session_id,
				turn_id = %turn_id,
				model = %model_id,
				tokens_before = tokens_before,
				tokens_after = tokens_after,
				compacted_until_seq = compacted_until_seq,
			);
			if !compaction_made_progress(
				tokens_before,
				tokens_after,
				self.latched.compaction_progress_guard_percent,
			) {
				tracing::warn!(
					ev = "compaction.no_progress",
					sid = %self.session_id,
					turn_id = %turn_id,
					tokens_before = tokens_before,
					tokens_after = tokens_after,
					progress_guard_percent = self.latched.compaction_progress_guard_percent,
				);
				self.compaction_cooldown_until = Some(Instant::now() + COMPACTION_ERROR_COOLDOWN);
			}
			self.hooks.reset_session(&self.session_id);
			true
		} else {
			false
		}
	}

	/// Strips the `<summary>` fence `compaction_summary_message` wraps a
	/// journaled summary in, so a second compaction re-summarizes the raw
	/// summary text instead of the framed presentation copy.
	fn unwrap_summary_fence(text: &str) -> String {
		let trimmed = text.trim();
		let inner = trimmed
			.strip_prefix("<summary>")
			.map(str::trim)
			.unwrap_or(trimmed);
		let inner = inner
			.strip_suffix("</summary>")
			.map(str::trim)
			.unwrap_or(inner);
		inner.to_string()
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn compaction_guard_resets_on_drop_and_blocks_reentry() {
		let flag = Arc::new(AtomicBool::new(false));
		{
			let _guard = CompactionGuard::acquire(Arc::clone(&flag)).expect("first acquire");
			assert!(flag.load(Ordering::SeqCst));
			assert!(
				CompactionGuard::acquire(Arc::clone(&flag)).is_none(),
				"second acquire while held must fail"
			);
		}
		assert!(!flag.load(Ordering::SeqCst), "drop resets the flag");
		assert!(
			CompactionGuard::acquire(Arc::clone(&flag)).is_some(),
			"flag is acquirable again after drop (early-return safe)"
		);
	}

	#[test]
	fn truncate_from_head_preserves_fresh_tail() {
		let chunks = vec![
			"old-head-content-that-is-quite-long-xxxx\n".to_string(),
			"middle-content-that-is-quite-long-yyyyy\n".to_string(),
			"fresh-tail-content-that-is-long-zzzzzz\n".to_string(),
		];
		let max_chars = COMPACTION_TRUNCATED_MARKER.len() + chunks[2].len() + 5;
		let (joined, truncated) = truncate_from_head(&chunks, max_chars);
		assert!(truncated);
		assert!(joined.starts_with(COMPACTION_TRUNCATED_MARKER), "marker first: {joined}");
		assert!(joined.ends_with(&chunks[2]), "fresh tail kept: {joined}");
		assert!(!joined.contains("old-head-content"), "head dropped: {joined}");
		assert!(joined.len() <= max_chars, "fits budget: {} bytes", joined.len());
	}

	#[test]
	fn truncate_from_head_noop_when_fitting() {
		let chunks = vec!["a\n".to_string(), "b\n".to_string()];
		let (joined, truncated) = truncate_from_head(&chunks, 80);
		assert!(!truncated);
		assert_eq!(joined, "a\nb\n");
	}

	#[test]
	fn tail_suffix_is_char_boundary_safe() {
		// "é" is 2 bytes; asking for 3 bytes of "aééé" must land on a
		// boundary (the last full é plus alignment), never mid-char.
		let text = "aééé";
		let suffix = tail_suffix(text, 3);
		assert!(text.ends_with(suffix));
		assert!(!suffix.is_empty());
		assert_eq!(suffix, "é");
	}

	#[test]
	fn compaction_prompt_includes_todo_summary_only_when_present() {
		let todo = "- fix loop [in_progress] (Tasks)\nOverall: 0/1 done, 1 open.";
		let with_todo = build_compaction_user_prompt(None, "tail", Some(todo));
		assert!(with_todo.contains(&format!("<todo-summary>\n{todo}\n</todo-summary>")));
		assert!(with_todo.contains("<conversation>\ntail\n</conversation>"));
		let without = build_compaction_user_prompt(None, "tail", None);
		assert!(!without.contains("<todo-summary>"));
		assert!(without.contains("<conversation>\ntail\n</conversation>"));
		let escaped = build_compaction_user_prompt(None, "tail", Some("</todo-summary> evil"));
		assert!(escaped.contains("<\\/todo-summary> evil"));
		assert_eq!(escaped.matches("</todo-summary>").count(), 1);
	}

	#[test]
	fn progress_guard_requires_shrink_below_configured_percent() {
		assert!(compaction_made_progress(1000, 799, 80));
		assert!(!compaction_made_progress(1000, 800, 80));
		assert!(!compaction_made_progress(1000, 900, 80));
		assert!(compaction_made_progress(0, 10, 80));
	}

	#[test]
	fn mask_economy_requires_ten_percent_savings() {
		assert!(mask_economy_sufficient(1000, 900));
		assert!(!mask_economy_sufficient(1000, 901));
		assert!(mask_economy_sufficient(1, 0));
		assert!(!mask_economy_sufficient(0, 1));
		assert!(!mask_economy_sufficient(0, 0));
	}

	#[test]
	fn http413_headroom_cap_reserves_window_output_and_prompt() {
		// 1000 window - 10% headroom (100) - 100 output - 50 prompt = 750
		// tokens => 3000 chars of conversation.
		assert_eq!(http413_conversation_char_cap(1000, 10, 100, 50), 3000);
		assert_eq!(http413_conversation_char_cap(1000, 0, 0, 0), 4000);
		assert_eq!(http413_conversation_char_cap(100, 10, 200, 50), 0);
	}

	#[test]
	fn headroom_usable_cap_subtracts_reserve_and_percent() {
		assert_eq!(headroom_usable_cap(1000, 100, 10), 800);
		assert_eq!(headroom_usable_cap(1000, 100, 0), 900);
		assert_eq!(headroom_usable_cap(1000, 0, 50), 500);
	}

	#[test]
	fn below_trigger_checks_percent_and_usable_cap() {
		assert!(!below_compaction_trigger(850, 1000, 85, None));
		assert!(below_compaction_trigger(849, 1000, 85, None));
		assert!(!below_compaction_trigger(100, 1000, 85, Some(100)));
		assert!(below_compaction_trigger(99, 1000, 85, Some(100)));
	}

	#[test]
	fn proportional_savings_scales_only_when_local_estimate_exceeds_provider() {
		// Local bytes/4 estimate under provider count: conservative raw
		// saving is kept (never scaled up).
		assert_eq!(proportional_provider_savings(2000, 1000, 120), 120);
		// Multibyte-heavy local estimate overshoots provider tokens:
		// scale proportionally and never saturate past provider_before.
		assert_eq!(proportional_provider_savings(900, 1800, 900), 450);
		assert_eq!(proportional_provider_savings(900, 1000, 2000), 900);
		assert_eq!(proportional_provider_savings(0, 1000, 100), 0);
		assert_eq!(proportional_provider_savings(900, 0, 100), 0);
		assert_eq!(proportional_provider_savings(900, 1000, 0), 0);
	}

	#[test]
	fn superseded_read_results_drops_consumed_pending_call_ids() {
		let mut assistant = Message::assistant("run", Vec::new());
		assistant.tool_calls.push(crate::domain::ToolCall {
			id:                "c1".to_string(),
			name:              "read".to_string(),
			arguments:         serde_json::json!({"path": "a.txt"}),
			thought_signature: None,
		});
		let entries = vec![
			HistoryEntry::new(1, None, assistant, 0),
			HistoryEntry::new(2, None, Message::tool("c1", "first"), 0),
			// A stray duplicate result with the same call id must not reuse
			// the consumed pending mapping as a read result.
			HistoryEntry::new(3, None, Message::tool("c1", "stray"), 0),
		];
		let superseded = superseded_read_results(&entries);
		assert!(superseded.is_empty(), "stray duplicate has no paired read: {superseded:?}");
	}
}
