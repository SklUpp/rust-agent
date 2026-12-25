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
    /** Sum of per-request stream durations (ms) in this turn. */
    val requestDurationMs: Long? = null,
    /** Provider-reported cost summed over requests that reported one. */
    val cost: Double? = null,
    val premiumRequests: Long? = null,
    val outcome: ChatTurnOutcome = ChatTurnOutcome.Completed,
)

/**
 * Pure collapsed-footer segment keys: in/out + cache (always, once usage
 * is known) plus the throughput rate when computable. Duration is NOT
 * a metric segment anymore — it lives in the left time label next to
 * the turn start time (user QA: turn time must sit next to the time,
 * and the rate must never be ellipsized behind `...`).
 */
internal fun turnFooterCollapsedSegmentKeys(
    summary: ChatTurnSummary,
    @Suppress("UNUSED_PARAMETER") durationMs: Long?,
): List<String> {
    if (!summary.hasAssistant) return emptyList()
    return buildList {
        if (summary.tokensIn != null) {
            add("in")
            add("out")
            add("cache")
        }
        val requestDurationMs = summary.requestDurationMs
        val tokensOut = summary.tokensOut
        if (requestDurationMs != null && requestDurationMs > 100L && tokensOut != null && tokensOut > 0L) {
            add("rate")
        }
    }
}

/** Pure expanded-detail segment keys (everything not collapsed). */
internal fun turnFooterDetailSegmentKeys(summary: ChatTurnSummary): List<String> = buildList {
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
    // Duration ALWAYS sits next to the turn start time (user QA),
    // regardless of assistant presence; it is never part of the
    // metrics row (whose segments may ellipsize — duration may not).
    val timeLabel = buildString {
        append(time ?: "")
        durationMs?.takeIf { it > 0L }?.let { elapsed ->
            if (isNotEmpty()) append(" | ")
            append(formatDuration(elapsed))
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
            // Was bottom=xxl (32dp): text sat high in its block and the
            // gap to the next block ballooned to 44dp. xs/md restores
            // the feed rhythm (audit: 20-24dp total to next block).
            .padding(top = LocalAragentSpacingTokens.current.xs, bottom = LocalAragentSpacingTokens.current.md),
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
                    // Time ellipsizes under pressure but carries the
                    // full label in semantics; duration is a separate
                    // unweighted, never-ellipsized text (user QA).
                    Text(
                        text = time ?: "",
                        style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier
                            .weight(1f)
                            .semantics { contentDescription = timeLabel },
                    )
                    durationMs?.takeIf { it > 0L }?.let { elapsed ->
                        Text(
                            text = formatDuration(elapsed),
                            style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            softWrap = false,
                            overflow = TextOverflow.Visible,
                        )
                    }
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
    // OMP footer shape (usage-row.ts:35-72): in+cacheW out cacheRead
    // duration rate. cacheWrite is folded into the in segment only (OMP
    // usage-row semantics) — no separate segment, so displayed parts never
    // double-count. In/out use text arrows (↑/↓); cache is a labeled text
    // segment; clock/bolt are vectors. Token segments (in/out/cache)
    // render only when usage is known (tokensIn != null).
    val promptTokens = messagePromptTokens(summary.tokensIn, summary.cacheWrite)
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
            stringResource(R.string.chat_metrics_cache_read, summary.cacheRead?.let { formatTokens(it.coerceAtLeast(0L)) } ?: placeholder),
            key = "cache",
        )
    }
    // Duration lives in the left time label now (see ChatTurnFooter);
    // no duration segment here. Rate is a collapsed segment (key list);
    // cost/premium stay in expanded details.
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
    // Segment Row, NOT one ellipsizing Text (user QA: the clock/rate
    // metric was cut to `...` in both collapsed and expanded views).
    // Token segments (in/out/cache) may ellipsize under real pressure
    // (weight fill=false); the rate segment carries NO weight and
    // overflow=Visible — intrinsic width, never truncated, in BOTH
    // states. Footer tint sits one step dimmer than block fills
    // (hierarchy ladder: background < footer < ContainerLow < ...).
    val spacing = LocalAragentSpacingTokens.current
    val tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.75f)
    val metricStyle = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum")
    val collapsedKeys = turnFooterCollapsedSegmentKeys(summary, durationMs)
    val detailKeys = turnFooterDetailSegmentKeys(summary)
    val collapsedSegments = segments.filter { it.key in collapsedKeys }
    val detailSegments = segments.filter { it.key in detailKeys }
    val description = (collapsedSegments + detailSegments).joinToString(", ") { it.description }
    Column(modifier = modifier, horizontalAlignment = Alignment.End) {
        if (collapsedSegments.isNotEmpty()) {
            Row(
                modifier = Modifier.semantics(mergeDescendants = true) {
                    contentDescription = description
                },
                horizontalArrangement = Arrangement.spacedBy(spacing.dense, Alignment.End),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                collapsedSegments.forEach { segment ->
                    val neverEllipsize = segment.key == "rate"
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
                        modifier = if (neverEllipsize) {
                            Modifier
                        } else {
                            Modifier.weight(1f, fill = false)
                        },
                    ) {
                        if (segment.icon != null) {
                            Icon(
                                imageVector = segment.icon,
                                contentDescription = null,
                                tint = tint,
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                            )
                        }
                        Text(
                            text = segment.text,
                            style = metricStyle,
                            color = tint,
                            maxLines = 1,
                            softWrap = !neverEllipsize,
                            overflow = if (neverEllipsize) TextOverflow.Visible else TextOverflow.Ellipsis,
                        )
                    }
                }
            }
        }
        if (showDetails && detailSegments.isNotEmpty()) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(spacing.dense, Alignment.End),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                detailSegments.forEach { segment ->
                    Text(
                        text = segment.text,
                        style = metricStyle,
                        color = tint,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}
