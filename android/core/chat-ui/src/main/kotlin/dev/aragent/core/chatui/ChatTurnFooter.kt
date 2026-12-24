package dev.aragent.core.chatui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.clickable
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.formatChatTime
import dev.aragent.core.ui.formatCost
import dev.aragent.core.ui.formatDuration
import dev.aragent.core.ui.formatRate
import dev.aragent.core.ui.formatTokens
enum class ChatTurnOutcome {
    Completed,
    Cancelled,
    Interrupted,
    Failed,
}

/**
 * Aggregate metadata for one conversation turn (a user prompt plus all
 * assistant/tool activity until the next user prompt).
 */
data class ChatTurnSummary(
    val startedAt: Long? = null,
    val finishedAt: Long? = null,
    val hasAssistant: Boolean = false,
    val tokensIn: Long? = null,
    val tokensOut: Long? = null,
    val cacheRead: Long? = null,
    val cacheWrite: Long? = null,
    /** First measured TTFT (ms) of the turn's requests; shown only when measured. */
    val ttftMs: Long? = null,
    /** Sum of per-request stream durations (ms) in this turn. */
    val requestDurationMs: Long? = null,
    /** Provider-reported cost summed over requests that reported one. */
    val cost: Double? = null,
    val premiumRequests: Long? = null,
    val outcome: ChatTurnOutcome = ChatTurnOutcome.Completed,
)

/**
 * Pure collapsed-footer segment keys: in/out + cache (always, once usage
 * is known) plus duration when positive. No token segments when
 * [ChatTurnSummary.tokensIn] is null (no usage known) or no assistant.
 */
internal fun turnFooterCollapsedSegmentKeys(
    summary: ChatTurnSummary,
    durationMs: Long?,
): List<String> {
    if (!summary.hasAssistant) return emptyList()
    return buildList {
        if (summary.tokensIn != null) {
            add("in")
            add("out")
            add("cache")
        }
        if (durationMs != null && durationMs > 0L) add("duration")
    }
}

/** Pure expanded-detail segment keys (everything not collapsed). */
internal fun turnFooterDetailSegmentKeys(summary: ChatTurnSummary): List<String> = buildList {
    if ((summary.ttftMs ?: 0L) > 0L) add("ttft")
    val requestDurationMs = summary.requestDurationMs
    val tokensOut = summary.tokensOut
    if (requestDurationMs != null && requestDurationMs > 100L && tokensOut != null && tokensOut > 0L) {
        add("rate")
    }
    if ((summary.cost ?: 0.0) > 0.0) add("cost")
    if ((summary.premiumRequests ?: 0L) > 0L) add("premium")
}

/**
 * Compact turn-level footer: local start time and wall-clock duration on the
 * left; collapsed metrics show token usage (in/out) alongside duration, with
 * the remaining aggregated metrics behind the footer tap. Message cards
 * carry no per-message time/token footer.
 */
@Composable
fun ChatTurnFooter(
    summary: ChatTurnSummary,
    modifier: Modifier = Modifier,
) {
    val startedAt = summary.startedAt
    val finishedAt = summary.finishedAt
    val time = remember(startedAt, finishedAt) {
        formatChatTime(startedAt ?: finishedAt)
    }
    val durationMs = if (startedAt != null && finishedAt != null) {
        finishedAt - startedAt
    } else {
        null
    }
    val timeLabel = buildString {
        append(time ?: "")
        if (!summary.hasAssistant) {
            durationMs?.takeIf { it > 0L }?.let { elapsed ->
                if (isNotEmpty()) append(" | ")
                append(formatDuration(elapsed))
            }
        }
    }
    val showMetrics = summary.hasAssistant
    val showOutcome = summary.outcome != ChatTurnOutcome.Completed
    if (timeLabel.isEmpty() && !showMetrics && !showOutcome) return
    val outcomeLabel = when (summary.outcome) {
        ChatTurnOutcome.Completed -> stringResource(R.string.completed)
        ChatTurnOutcome.Cancelled -> stringResource(R.string.cancelled)
        ChatTurnOutcome.Interrupted -> stringResource(R.string.interrupted)
        ChatTurnOutcome.Failed -> stringResource(R.string.failed)
    }
    val outcomeColor = if (summary.outcome == ChatTurnOutcome.Failed) {
        MaterialTheme.colorScheme.error
    } else {
        MaterialTheme.colorScheme.onSurfaceVariant
    }
    var metricsExpanded by rememberSaveable(startedAt ?: 0L, finishedAt ?: 0L) { mutableStateOf(false) }
    Column(
        modifier = modifier
            .fillMaxWidth()
            .clickable { metricsExpanded = !metricsExpanded }
            .padding(top = 0.dp, bottom = LocalAragentSpacingTokens.current.xxl),
        verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.Top,
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
        ) {
            Row(
                modifier = Modifier.weight(1f),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
            ) {
                if (showOutcome) {
                    Text(
                        text = outcomeLabel,
                        style = MaterialTheme.typography.labelSmall,
                        fontWeight = FontWeight.SemiBold,
                        color = outcomeColor,
                        maxLines = 1,
                    )
                }
                if (timeLabel.isNotEmpty()) {
                    Text(
                        text = timeLabel,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (showMetrics) {
                TurnMetricsRow(
                    summary = summary,
                    durationMs = durationMs,
                    showDetails = metricsExpanded,
                    modifier = Modifier.weight(1.2f),
                )
            }
        }
    }
}

/** One footer metric: optional leading vector icon, value text, and a
 *  labeled accessibility description (icon segments default to their text). */
private data class TurnMetricSegment(
    val icon: ImageVector?,
    val text: String,
    val description: String = text,
    val key: String = "",
)

@Composable
private fun TurnMetricsRow(
    summary: ChatTurnSummary,
    durationMs: Long?,
    showDetails: Boolean = false,
    modifier: Modifier = Modifier,
) {
    if (!summary.hasAssistant) return
    val placeholder = stringResource(R.string.chat_metrics_placeholder)
    val segments = ArrayList<TurnMetricSegment>(8)
    // OMP footer shape (usage-row.ts:35-72): in+cacheW out cacheRead ttft
    // duration rate. cacheWrite is folded into the in segment only (OMP
    // usage-row semantics) — no separate segment, so displayed parts never
    // double-count. In/out use text arrows (↑/↓); cache is a labeled text
    // segment; clock/bolt are vectors. Token segments (in/out/cache)
    // render only when usage is known (tokensIn != null).
    val promptTokens = summary.tokensIn?.let { it + (summary.cacheWrite ?: 0L) }
    promptTokens?.let { prompt ->
        segments += TurnMetricSegment(
            null,
            "↑ " + formatTokens(prompt),
            stringResource(R.string.chat_metrics_in, formatTokens(prompt)),
            key = "in",
        )
        segments += TurnMetricSegment(
            null,
            "↓ " + (summary.tokensOut?.let { formatTokens(it) } ?: placeholder),
            stringResource(R.string.chat_metrics_out, summary.tokensOut?.let { formatTokens(it) } ?: placeholder),
            key = "out",
        )
        segments += TurnMetricSegment(
            null,
            stringResource(R.string.chat_metrics_cache_read, formatTokens(summary.cacheRead ?: 0L)),
            key = "cache",
        )
    }
    // Collapsed footer shows the token segments (in/out, above) alongside
    // duration (status/time live in the footer row to its left); the
    // remaining segments stay in the expanded details behind the tap.
    val durationSegment = durationMs?.takeIf { it > 0L }?.let { elapsed ->
        val elapsedText = formatDuration(elapsed)
        TurnMetricSegment(
            AragentIcons.Outlined.Clock,
            elapsedText,
            stringResource(R.string.chat_metrics_duration, elapsedText),
            key = "duration",
        )
    }
    summary.ttftMs?.takeIf { it > 0L }?.let { ttft ->
        segments += TurnMetricSegment(
            null,
            stringResource(R.string.chat_metrics_ttft, formatDuration(ttft)),
            key = "ttft",
        )
    }
    // Throughput over summed per-request durations (OMP usage-row.ts:64-69:
    // rate only when duration > 100ms), never over the whole multi-step
    // turn wall-clock, which includes tool execution and idle gaps.
    // Absent per-request durations hide the rate instead of fabricating it.
    val requestDurationMs = summary.requestDurationMs
    val tokensOut = summary.tokensOut
    if (requestDurationMs != null && requestDurationMs > 100L && tokensOut != null && tokensOut > 0L) {
        val rate = tokensOut * 1000.0 / requestDurationMs.toDouble()
        val rateText = formatRate(rate)
        segments += TurnMetricSegment(
            AragentIcons.Outlined.Bolt,
            stringResource(R.string.chat_metrics_throughput, rateText),
            stringResource(R.string.chat_metrics_rate, rateText),
            key = "rate",
        )
    }
    summary.cost?.takeIf { it > 0.0 }?.let { cost ->
        segments += TurnMetricSegment(
            null,
            stringResource(R.string.chat_metrics_cost, formatCost(cost, withSymbol = false)),
            key = "cost",
        )
    }
    summary.premiumRequests?.takeIf { it > 0L }?.let { premium ->
        segments += TurnMetricSegment(
            null,
            stringResource(R.string.chat_metrics_premium, formatTokens(premium)),
            key = "premium",
        )
    }
    // One Text with inline icon placeholders: single-line end ellipsis is
    // guaranteed by the text layout (segment Rows could measure later
    // segments to zero width instead), and one semantics node carries
    // labeled descriptions (in/out/cache/duration/rate) for TalkBack.
    // Collapsed shows in/out/cache tokens plus duration; ttft/rate/
    // cost/premium are details behind the footer tap (cache appears
    // once, in the collapsed line only).
    val tint = MaterialTheme.colorScheme.onSurfaceVariant
    val iconSize = with(LocalDensity.current) { LocalAragentDimensTokens.current.iconSm.toSp() }
    val collapsedKeys = turnFooterCollapsedSegmentKeys(summary, durationMs)
    val detailKeys = turnFooterDetailSegmentKeys(summary)
    val collapsedSegments = segments.filter { it.key in collapsedKeys } + listOfNotNull(durationSegment)
    val detailSegments = segments.filter { it.key in detailKeys }
    val inlineContent = collapsedSegments.mapIndexedNotNull { index, segment ->
        segment.icon?.let { icon ->
            "icon-$index" to InlineTextContent(
                Placeholder(iconSize, iconSize, PlaceholderVerticalAlign.Center),
            ) {
                Icon(
                    imageVector = icon,
                    contentDescription = null,
                    tint = tint,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                )
            }
        }
    }.toMap()
    val annotated = buildAnnotatedString {
        collapsedSegments.forEachIndexed { index, segment ->
            if (index > 0) append(" ")
            if (segment.icon != null) {
                appendInlineContent("icon-$index")
                append("\u2009")
            }
            append(segment.text)
        }
    }
    val description = (collapsedSegments + detailSegments).joinToString(", ") { it.description }
    Column(modifier = modifier, horizontalAlignment = Alignment.End) {
        if (collapsedSegments.isNotEmpty()) {
            Text(
                text = annotated,
                inlineContent = inlineContent,
                style = MaterialTheme.typography.labelSmall,
                color = tint,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                textAlign = TextAlign.End,
                modifier = Modifier.semantics(mergeDescendants = true) {
                    contentDescription = description
                },
            )
        }
        if (showDetails && detailSegments.isNotEmpty()) {
            Text(
                text = detailSegments.joinToString(" | ") { it.text },
                style = MaterialTheme.typography.labelSmall,
                color = tint,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                textAlign = TextAlign.End,
                modifier = if (collapsedSegments.isEmpty()) {
                    Modifier.semantics(mergeDescendants = true) { contentDescription = description }
                } else {
                    Modifier
                },
            )
        }
    }
}
