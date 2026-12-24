use std::sync::Arc;

use crate::{
	domain::{EventKind, Message, MessageRole, ModelRequest},
	engine::SessionActor,
	ports::{COMPACTION_SUMMARY_PREFIX, CancelSignal, estimate_message_tokens},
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
	/// cutting only at a user boundary so a turn (assistant + its tool
	/// results) is never split — deliberately narrower than OMP TS
	/// `findCutPoint` (compaction.ts:504-563). The dropped prefix is
	/// summarized with one dedicated model call through the existing
	/// gateway port; success journals one `session.compacted` event
/// (the fold then replaces the prefix with the framed summary),
/// failure/cancel/empty keeps the original history untouched and
/// journals no summary event — but billed usage (error details on
/// failure, response usage on empty) is still journaled as a
/// synthetic assistant row for `turn_id`, so session folds count
/// tokens the provider charged for the summarizer call.
	/// Single-flight via `compaction_in_flight`; corrupt/read-only
	/// sessions never reach an actor, so they never compact.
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
		let Some(ctx) = self.last_context.clone() else {
			return;
		};
		let Some(window) = ctx.window.filter(|w| *w > 0) else {
			return;
		};
		// Cross-multiply instead of comparing the integer-floored
		// display percent: 84.9% of the window must still trigger an
		// 85% threshold only when it truly reaches it.
		if ctx.used_tokens.saturating_mul(100)
			< u64::from(self.config.compaction_threshold_percent).saturating_mul(window)
		{
			return;
		}
		if self.history_seqs.len() != self.history.len() || self.history.len() < 2 {
			return;
		}
		let keep_recent = self
			.config
			.compaction_keep_recent_tokens
			.max(1)
			.min((window / 4).max(1));
		let mut acc = 0u64;
		let mut cut_idx = None;
		let mut tail_tokens = 0u64;
		for idx in (0..self.history.len()).rev() {
			acc = acc.saturating_add(estimate_message_tokens(&self.history[idx]));
			if acc >= keep_recent && self.history[idx].role == MessageRole::User && idx > 0 {
				cut_idx = Some(idx);
				// `acc` is exactly Σ estimate(history[cut_idx..]): reuse
				// it as the kept-tail tokens instead of re-estimating.
				tail_tokens = acc;
				break;
			}
		}
		let Some(cut_idx) = cut_idx else {
			return;
		};
		// Anti re-trigger loop: a prefix holding only the previous
		// summary has nothing new to fold into it.
		let dropped_has_real = self.history[..cut_idx]
			.iter()
			.any(|message| !message.text.starts_with(COMPACTION_SUMMARY_PREFIX));
		if !dropped_has_real {
			return;
		}
		let compacted_until_seq = self.history_seqs[cut_idx - 1];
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
		'build: for message in &self.history[..cut_idx] {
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
		let mut user_prompt = String::new();
		if let Some(previous) = &previous_summary {
			user_prompt.push_str(&format!(
				"<previous-summary>\n{previous}\n</previous-summary>\n\nUpdate that summary with the new conversation below: merge, do not nest headings.\n\n"
			));
		}
		user_prompt.push_str(&format!(
			"<conversation>\n{conversation}\n</conversation>\n\nWrite the structured summary now (Goals / Decisions / Files and commands / Current state / Next steps)."
		));
		let tokens_before = ctx.used_tokens;
		self.compaction_in_flight = true;
		let request = ModelRequest {
			model: model_id.to_string(),
			system_messages: Vec::new(),
			messages: std::borrow::Cow::Owned(vec![
				Message::system(COMPACTION_SYSTEM_PROMPT),
				Message::user(user_prompt),
			]),
			first_user_override: None,
			tools: std::borrow::Cow::Borrowed(&[]),
		};
		let result = self
			.model
			.stream(request, cancel.clone(), Arc::new(|_| {}))
			.await;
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
				self.compaction_in_flight = false;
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
			self.compaction_in_flight = false;
			return;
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
		self.compaction_in_flight = false;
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
