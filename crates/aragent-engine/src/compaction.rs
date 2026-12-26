use std::{
	sync::Arc,
	time::{Duration, Instant},
};

use crate::{
	domain::{EventKind, HistoryEntry, Message, MessageRole, ModelRequest},
	engine::SessionActor,
	ports::{COMPACTION_SUMMARY_PREFIX, CancelSignal, ModelGateway, estimate_message_tokens},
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
const COMPACTION_SYSTEM_PROMPT: &str = "You summarize coding-agent conversations so the agent can continue with only your summary plus recent messages. Be faithful: never invent goals, decisions, files, or results that are not in the conversation. Write a compact structured summary with exactly these sections:\n## Goals\n## Decisions\n## Files and commands\n## Current state\n## Next steps\nInclude concrete file paths, identifiers, and error messages where they matter. Omit pleasantries and verbatim tool output unless a specific value must be preserved.";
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
		if self.compaction_in_flight {
			return;
		}
		if self
			.compaction_cooldown_until
			.is_some_and(|deadline| deadline > Instant::now())
		{
			return;
		}
		let Some(ctx) = self.last_context.clone() else {
			return;
		};
		// Window: the last reply's window when known, else whatever
		// the gateway has already learned (a turn can stream before
		// any `models.list` RPC populated the engine cache), else the
		// legacy 128k fallback — without one of these compaction
		// could never trigger on such a turn at all.
		let window = ctx
			.window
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
		// 85% threshold only when it truly reaches it.
		if ctx.used_tokens.saturating_mul(100)
			< u64::from(self.config.compaction_threshold_percent).saturating_mul(window)
		{
			return;
		}
		if self.history.len() < 2 {
			return;
		}
		let keep_recent = self
			.config
			.compaction_keep_recent_tokens
			.max(1)
			.min((window / 4).max(1));
		// `acc` from the finder is exactly Σ estimate(history[cut..]):
		// reused as the kept-tail tokens instead of re-estimating.
		// User boundaries win; assistant boundaries are the fallback
		// for histories with no user cut at the budget.
		let Some((cut_idx, tail_tokens)) = find_compaction_cut(&self.history, keep_recent, false)
			.or_else(|| find_compaction_cut(&self.history, keep_recent, true))
		else {
			return;
		};
		// Anti re-trigger loop: a prefix holding only the previous
		// summary has nothing new to fold into it.
		let dropped_has_real = self.history[..cut_idx]
			.iter()
			.any(|entry| !entry.message.text.starts_with(COMPACTION_SUMMARY_PREFIX));
		if !dropped_has_real {
			return;
		}
		let compacted_until_seq = self.history[cut_idx - 1].seq;
		let mut previous_summary: Option<String> = None;
		let mut conversation = String::new();
		let mut input_truncated = false;
		// Build the summarizer input incrementally, stopping at the
		// cap: a chunk that crosses it contributes only its fitting
		// prefix (char-boundary adjusted), matching the old
		// build-unbounded-then-truncate output without ever holding
		// more than one chunk past the cap.
		let push_capped = |conversation: &mut String, chunk: &str| -> bool {
			let remaining = MAX_COMPACTION_INPUT_CHARS.saturating_sub(conversation.len());
			if chunk.len() <= remaining {
				conversation.push_str(chunk);
				true
			} else {
				let mut end = remaining;
				while end > 0 && !chunk.is_char_boundary(end) {
					end -= 1;
				}
				conversation.push_str(&chunk[..end]);
				false
			}
		};
		'build: for entry in &self.history[..cut_idx] {
			let message = &entry.message;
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
			if !push_capped(&mut conversation, &format!("[{role}] {}\n", message.text)) {
				input_truncated = true;
				break 'build;
			}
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
			if !extra.is_empty() && !push_capped(&mut conversation, &extra) {
				input_truncated = true;
				break 'build;
			}
			for call in &message.tool_calls {
				let chunk = format!("[tool call] {} {}\n", call.name, call.arguments);
				if !push_capped(&mut conversation, &chunk) {
					input_truncated = true;
					break 'build;
				}
			}
		}
		if input_truncated {
			conversation.push_str("\n[…truncated for summarization]");
		}
		// A literal closing fence inside the summarized text must not
		// terminate the fenced blocks early (prompt injection via
		// recovered conversation/tool content).
		let conversation = conversation.replace("</conversation>", "<\\/conversation>");
		let mut user_prompt = String::new();
		if let Some(previous) = &previous_summary {
			let previous = previous.replace("</previous-summary>", "<\\/previous-summary>");
			user_prompt.push_str(&format!(
				"<previous-summary>\n{previous}\n</previous-summary>\n\nUpdate that summary with the new conversation below: merge, do not nest headings.\n\n"
			));
		}
		user_prompt.push_str(&format!(
			"<conversation>\n{conversation}\n</conversation>\n\nWrite the structured summary now (Goals / Decisions / Files and commands / Current state / Next steps)."
		));
		let tokens_before = ctx.used_tokens;
		// Single-flight: set around the awaited summarize+journal call
		// and reset unconditionally after it. No guard value is held
		// across the await (a raw-pointer guard broke the Send-ness of
		// the actor future); the extracted method's early returns
		// cannot skip the reset because control always returns here.
		self.compaction_in_flight = true;
		self
			.summarize_and_journal_compaction(
				model_id,
				turn_id,
				cancel,
				system_tokens,
				compacted_until_seq,
				tokens_before,
				tail_tokens,
				user_prompt,
			)
			.await;
		self.compaction_in_flight = false;
	}

	/// Summarizes the dropped prefix and journals the compaction (or
	/// the billed-usage fallback on failure/empty). Called with
	/// `compaction_in_flight` already set by `maybe_compact_history`,
	/// which resets it after this returns.
	async fn summarize_and_journal_compaction(
		&mut self,
		model_id: &str,
		turn_id: &str,
		cancel: &CancelSignal,
		system_tokens: u64,
		compacted_until_seq: u64,
		tokens_before: u64,
		tail_tokens: u64,
		user_prompt: String,
	) {
		let request = ModelRequest {
			model:               model_id.to_string(),
			system_messages:     Vec::new(),
			messages:            Arc::new(vec![
				Message::system(COMPACTION_SYSTEM_PROMPT),
				Message::user(user_prompt),
			]),
			first_user_override: None,
			tools:               std::borrow::Cow::Borrowed(&[]),
			thinking_level:      None,
			max_output_tokens:   None,
		};
		let result = self.model.complete_oneshot(request, cancel.clone()).await;
		let (summary, compaction_usage) = match result {
			Ok(response) => (response.text.trim().to_string(), response.usage),
			Err(error) => {
				eprintln!("[compaction] summarization failed, history kept: {error}");
				if let Some(usage) = Self::usage_from_error_details(&error) {
					if let Err(journal_error) = self
						.journal_pending_attempt_usage(turn_id, model_id, &Some(usage), "")
						.await
					{
						eprintln!("[compaction] failed-usage journal failed: {journal_error}");
					}
				}
				self.compaction_cooldown_until = Some(Instant::now() + COMPACTION_ERROR_COOLDOWN);
				return;
			},
		};
		if summary.is_empty() {
			eprintln!("[compaction] summarization returned empty, history kept");
			if let Err(journal_error) = self
				.journal_pending_attempt_usage(turn_id, model_id, &compaction_usage, "")
				.await
			{
				eprintln!("[compaction] empty-usage journal failed: {journal_error}");
			}
			self.compaction_cooldown_until = Some(Instant::now() + COMPACTION_ERROR_COOLDOWN);
			return;
		}
		self.compaction_cooldown_until = None;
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
		let appended = self
			.append_event(EventKind::ContextCompacted {
				summary,
				compacted_until_seq,
				tokens_before,
				tokens_after,
				model: Some(model_id.to_string()),
				usage: compaction_usage,
			})
			.await;
		if let Err(error) = appended {
			eprintln!("[compaction] journal append failed, history kept: {error}");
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
