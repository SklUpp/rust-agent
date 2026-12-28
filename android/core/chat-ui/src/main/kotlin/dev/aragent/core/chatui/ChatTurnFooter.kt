package dev.aragent.core.chatui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.remember
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.MetaDivider
import dev.aragent.core.ui.formatChatTime
import dev.aragent.core.ui.formatCost
import dev.aragent.core.ui.formatDuration
import dev.aragent.core.ui.formatRate
import dev.aragent.core.ui.formatTokens
import dev.aragent.core.ui.tnum
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.systemFontWeightAdjustment
import dev.aragent.core.ui.AragentAlpha
import kotlinx.coroutines.delay
/** Live-duration tick interval for running turns (Cards+Cleanup). */
private const val LIVE_DURATION_TICK_MS = 1000L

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
@Immutable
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

/** Backend-reported turn cache-read value, straight from the summary
 *  (never locally summed); null when absent or non-positive. */
internal fun turnFooterCacheRead(summary: ChatTurnSummary): Long? =
    summary.cacheRead?.takeIf { it > 0L }

/**
 * Pure collapsed-footer segment keys: in/out once usage is known,
 * `cache` when the backend reported a positive turn cache-read, plus
 * the throughput rate when computable. Duration is NOT a metric
 * segment anymore — it lives in the left time label next to the turn
 * start time (user QA: turn time must sit next to the time, and the
 * rate must never be ellipsized behind `...`).
 */
internal fun turnFooterCollapsedSegmentKeys(
    summary: ChatTurnSummary,
): List<String> {
    // Package 6: no hasAssistant gate — footer shows on any completion.
    return buildList {
        if (messagePromptTokens(summary.tokensIn, summary.cacheWrite) != null) {
            add("in")
            add("out")
        }
        if (turnFooterCacheRead(summary) != null) {
            add("cache")
        }
        val requestDurationMs = summary.requestDurationMs
        val tokensOut = summary.tokensOut
        if (requestDurationMs != null && requestDurationMs > 100L && tokensOut != null && tokensOut > 0L) {
            add("rate")
        }
    }
}

/** Pure expanded-detail segment keys. Package 6 (owner): cost/premium
 *  removed from the UI entirely — no detail segments remain. */
internal fun turnFooterDetailSegmentKeys(@Suppress("UNUSED_PARAMETER") summary: ChatTurnSummary): List<String> =
    emptyList()

/**
 * Compact turn-level footer: local start time and wall-clock duration on the
 * left; collapsed metrics show token usage (in/out/rate)
 * on one horizontally scrollable line, with the remaining aggregated
 * metrics behind the footer tap. Message cards carry no per-message
 * time/token footer.
 */
@Composable
fun ChatTurnFooter(
    summary: ChatTurnSummary,
    modifier: Modifier = Modifier,
) {
    val startedAt = summary.startedAt
    val finishedAt = summary.finishedAt
    // Completed turns show the finish time; running turns show the
    // start time (mockup/rules: completed → end, running → start).
    val time = remember(startedAt, finishedAt, summary.outcome) {
        val shownAt = if (summary.outcome == ChatTurnOutcome.Completed) {
            finishedAt ?: startedAt
        } else {
            startedAt ?: finishedAt
        }
        formatChatTime(shownAt)
    }
    // Live duration for running turns (Cards+Cleanup): a 1s tick
    // recomposes only this footer line, never the whole timeline.
    var liveNowMs by remember(startedAt, summary.outcome) { mutableStateOf(System.currentTimeMillis()) }
    LaunchedEffect(startedAt, summary.outcome) {
        if (startedAt != null && finishedAt == null) {
            while (true) {
                delay(LIVE_DURATION_TICK_MS)
                liveNowMs = System.currentTimeMillis()
            }
        }
    }
    val durationMs = if (startedAt != null && finishedAt != null) {
        finishedAt - startedAt
    } else if (startedAt != null) {
        (liveNowMs - startedAt).coerceAtLeast(0L)
    } else {
        null
    }
    // Duration ALWAYS sits next to the turn start time (user QA),
    // regardless of assistant presence; it is never part of the
    // metrics row (whose segments never ellipsize — neither may it).
    // The two text segments are separated by MetaDivider, not a dot.
    val durationLabel = durationMs?.takeIf { it > 0L }?.let(::formatDuration)
    val timeLabel = listOfNotNull(time, durationLabel).joinToString(" ")
    // Package 6 (owner): footer shows on any turn completion (even
    // single text/tool/thinking turns), not only with assistant text.
    val showMetrics = true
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
    val fontWeightAdjustment = systemFontWeightAdjustment()
    var metricsExpanded by rememberSaveable(startedAt ?: 0L, finishedAt ?: 0L) { mutableStateOf(false) }
    // Tapping only toggles the detail row; with no cost/premium detail
    // segments to show the footer must not present as clickable.
    val hasDetails = showMetrics && turnFooterDetailSegmentKeys(summary).isNotEmpty()
    Column(
        modifier = modifier
            .fillMaxWidth()
            .then(if (hasDetails) Modifier.clickable { metricsExpanded = !metricsExpanded } else Modifier)
            // Top=0 (user QA round 2: void above the footer is Lazy
            // spacedBy alone). Bottom=md kept (user decision on review
            // nits: the xs bottom variant shrank the tap target).
            .padding(top = 0.dp, bottom = LocalAragentSpacingTokens.current.md),
        verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.Top,
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
        ) {
            Row(
                modifier = Modifier.weight(1f),
                horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
                // CenterVertically: the duration pill is ~4dp taller
                // than labelSmall text; Top left its baseline ~2dp low.
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (showOutcome) {
                    Text(
                        text = outcomeLabel,
                        style = MaterialTheme.typography.labelSmall,
                        fontWeight = normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment),
                        color = outcomeColor,
                        maxLines = 1,
                    )
                }
                if (timeLabel.isNotEmpty()) {
                    // No pill background (§8): plain `HH:mm | duration`
                    // segments; semantics carry the full label.
                    Row(
                        modifier = Modifier
                            .weight(1f)
                            .semantics(mergeDescendants = true) { contentDescription = timeLabel },
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        if (!time.isNullOrEmpty()) {
                            Text(
                                text = time,
                                style = MaterialTheme.typography.labelSmall.tnum,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        if (!time.isNullOrEmpty() && durationLabel != null) {
                            MetaDivider()
                        }
                        if (durationLabel != null) {
                            Text(
                                text = durationLabel,
                                style = MaterialTheme.typography.labelSmall.tnum,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                            )
                        }
                    }
                }
            }
            if (showMetrics) {
                // Weighted share bounds the metrics column (time row
                // keeps its own share — no starvation either way);
                // segments inside render at intrinsic width, never
                // ellipsize per segment, and stay on one scrollable line
                // instead of clipping at the right edge under pressure.
                TurnMetricsRow(summary = summary, showDetails = metricsExpanded, modifier = Modifier.weight(1.2f))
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

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun TurnMetricsRow(
    summary: ChatTurnSummary,
    showDetails: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val placeholder = stringResource(R.string.chat_metrics_placeholder)
    val segments = ArrayList<TurnMetricSegment>(8)
    // OMP turn footer shape (usage-row.ts TurnUsageSummary): turn input
    // is billedInput summed over the turn's requests (input + cacheWrite
    // folded in — no separate write segment, so displayed parts never
    // double-count); cache reads stay OUT of the turn total (they
    // re-read the context each request) and remain only on the
    // per-message footer. In/out use text arrows (↑/↓); clock/bolt are
    // vectors. In/out render only when prompt usage is known
    // (tokensIn or cacheWrite reported).
    val promptTokens = messagePromptTokens(summary.tokensIn, summary.cacheWrite)
    promptTokens?.let { prompt ->
        segments += TurnMetricSegment(
            AragentIcons.Outlined.ArrowUpward,
            formatTokens(prompt),
            stringResource(R.string.chat_metrics_in, formatTokens(prompt)),
            key = "in",
        )
        segments += TurnMetricSegment(
            AragentIcons.Outlined.ArrowDownward,
            formatTokens(summary.tokensOut ?: 0L),
            stringResource(R.string.chat_metrics_out, summary.tokensOut?.let { formatTokens(it) } ?: placeholder),
            key = "out",
        )
    }
    // Cache reads come straight from the backend turn summary (no local
    // summing, no word "cache"/"кэш" in the label): a 12dp mono icon plus
    // the formatted value right after ↓ (§8).
    turnFooterCacheRead(summary)?.let { cacheRead ->
        val formatted = formatTokens(cacheRead)
        segments += TurnMetricSegment(
            AragentIcons.Outlined.FloppyDisk,
            formatted,
            stringResource(R.string.chat_metrics_cache_read, formatted),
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
    // Package 6 (owner): cost/premium segments removed from UI.
    // Segment Row, NOT one ellipsizing Text (user QA: metrics cut to
    // `...`). Every collapsed segment renders at intrinsic width,
    // softWrap=false, overflow=Visible on ONE line: under pressure the
    // row scrolls horizontally (starting scrolled to the end so the
    // rate stays visible) instead of wrapping the rate to a second
    // line or clipping it at the edge. The metrics column carries a
    // weighted share of the footer row, so the time label keeps its
    // own share. The detail row keeps wrapping content (no
    // fillMaxWidth): inside the weighted share it stays bounded, and
    // wrap-content keeps the starvation-proof shape from the
    // unweighted variant (review blocker history).
    // Footer tint sits one step dimmer than block fills (hierarchy
    // ladder: background < footer < ContainerLow < ...).
    val spacing = LocalAragentSpacingTokens.current
    val tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha75)
    val metricStyle = MaterialTheme.typography.labelSmall.tnum
    val collapsedKeys = turnFooterCollapsedSegmentKeys(summary)
    val detailKeys = turnFooterDetailSegmentKeys(summary)
    val collapsedSegments = segments.filter { it.key in collapsedKeys }
    val detailSegments = segments.filter { it.key in detailKeys }
    val description = (collapsedSegments + detailSegments).joinToString(", ") { it.description }
    val metricsScrollState = rememberScrollState()
    Column(modifier = modifier, horizontalAlignment = Alignment.End) {
        if (collapsedSegments.isNotEmpty()) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .semantics(mergeDescendants = true) {
                        contentDescription = description
                    },
                contentAlignment = Alignment.CenterEnd,
            ) {
                Row(
                    modifier = Modifier.horizontalScroll(metricsScrollState),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(spacing.sm),
                ) {
                    collapsedSegments.forEach { segment ->
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
                        ) {
                            if (segment.icon != null) {
                                val iconSize = if (segment.key == "cache") {
                                    12.dp
                                } else {
                                    LocalAragentDimensTokens.current.iconSm
                                }
                                Icon(
                                    imageVector = segment.icon,
                                    contentDescription = null,
                                    tint = tint,
                                    modifier = Modifier.size(iconSize),
                                )
                            }
                            Text(
                                text = segment.text,
                                style = metricStyle,
                                color = tint,
                                maxLines = 1,
                                softWrap = false,
                                overflow = TextOverflow.Visible,
                            )
                        }
                    }
                }
            }
        }
        if (showDetails && detailSegments.isNotEmpty()) {
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(spacing.sm, Alignment.End),
                verticalArrangement = Arrangement.spacedBy(spacing.xxs),
            ) {
                detailSegments.forEach { segment ->
                    Text(
                        text = segment.text,
                        style = metricStyle,
                        color = tint,
                        maxLines = 1,
                        softWrap = false,
                        overflow = TextOverflow.Visible,
                    )
                }
            }
        }
    }
}
