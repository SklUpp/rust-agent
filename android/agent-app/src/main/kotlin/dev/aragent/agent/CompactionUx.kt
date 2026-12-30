package dev.aragent.agent

import dev.aragent.core.ui.formatTokens

/** Context-load percent at which the compaction warning banner appears
 *  (mirrors the engine's default compaction threshold). */
internal const val CONTEXT_COMPACT_BANNER_PERCENT = 85

/** Successful compaction token delta for the feedback banner. */
data class CompactionFeedback(
    val tokensBefore: Long,
    val tokensAfter: Long,
)

/** True once the context-load pill reaches the compaction warning zone. */
internal fun shouldShowCompactionBanner(contextPercent: Int?): Boolean =
    contextPercent != null && contextPercent >= CONTEXT_COMPACT_BANNER_PERCENT

/** Single-flight guard for manual `session.compact`: one request at a
 *  time, only on an idle, connected, writable session with a model (the
 *  engine needs a summarizer model and rejects compactions mid-turn). */
internal fun canRequestManualCompaction(state: AgentChatUiState): Boolean =
    state.connected &&
        !state.connecting &&
        !state.running &&
        !state.sessionBusy &&
        !state.sessionInfo.corrupt &&
        !state.compactionInFlight &&
        !state.sessionId.isNullOrBlank() &&
        state.model.isNotBlank()

/** Validates the token pair from a `session.compacted` event: both sides
 *  must be positive for the "N → M" feedback. */
internal fun compactionFeedbackFor(tokensBefore: Long, tokensAfter: Long): CompactionFeedback? =
    if (tokensBefore > 0L && tokensAfter > 0L) {
        CompactionFeedback(tokensBefore, tokensAfter)
    } else {
        null
    }

/** Locale-neutral "N → M" token delta; the localized label wraps it. */
internal fun formatCompactionDelta(feedback: CompactionFeedback): String =
    "${formatTokens(feedback.tokensBefore)} → ${formatTokens(feedback.tokensAfter)}"
