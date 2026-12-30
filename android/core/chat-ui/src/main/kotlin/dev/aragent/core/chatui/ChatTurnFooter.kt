package dev.aragent.core.chatui

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.formatChatTime
import dev.aragent.core.ui.formatRate
import dev.aragent.core.ui.formatTokens
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.systemFontWeightAdjustment
import dev.aragent.core.ui.tnum

/** Milliseconds per second for the turn speed metric. */
private const val TURN_FOOTER_MS_PER_SECOND = 1_000.0

/** Segment key for the turn output speed; hidden first under width pressure. */
private const val SPEED_SEGMENT_KEY = "speed"

/** Fixed 12dp cache icon size. */
private const val CACHE_ICON_DP = 12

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

/** Turn output speed (tok/s), null when output tokens or request duration
 *  are absent or non-positive. */
internal fun turnFooterRate(tokensOut: Long?, durationMs: Long?): Double? {
    val out = tokensOut
    val duration = durationMs
    if (out == null || duration == null) return null
    return if (out <= 0L || duration <= 0L) {
        null
    } else {
        out * TURN_FOOTER_MS_PER_SECOND / duration
    }
}

/**
 * Pure collapsed-footer segment keys in visual order: in/out once prompt
 * usage is known, `cache` when the backend reported a positive turn
 * cache-read, and `speed` when output tokens and request duration exist.
 * Clock time is rendered separately on the left.
 */
internal fun turnFooterCollapsedSegmentKeys(
    summary: ChatTurnSummary,
): List<String> = buildList {
    if (messagePromptTokens(summary.tokensIn) != null) {
        add("in")
        add("out")
    }
    if (turnFooterCacheRead(summary) != null) {
        add("cache")
    }
    if (turnFooterRate(summary.tokensOut, summary.requestDurationMs) != null) {
        add(SPEED_SEGMENT_KEY)
    }
}

/**
 * Drops `speed` first when the row is too narrow for every segment.
 * Time, in/out, and cache are never dropped: the metrics line stays
 * horizontally scrollable for whatever remains.
 */
internal fun selectTurnFooterSegmentKeys(
    keys: List<String>,
    widthsPx: Map<String, Int>,
    availableWidthPx: Int,
    gapPx: Int,
): List<String> {
    if (keys.isEmpty()) return emptyList()
    val fullWidthPx = keys.sumOf { widthsPx[it] ?: 0 } +
        gapPx * (keys.size - 1).coerceAtLeast(0)
    return if (fullWidthPx <= availableWidthPx) {
        keys
    } else {
        keys.filterNot { it == SPEED_SEGMENT_KEY }
    }
}

/** One footer metric: optional leading vector icon, value text, and a
 *  labeled accessibility description (icon segments default to their text). */
private data class TurnMetricSegment(
    val key: String,
    val icon: ImageVector?,
    val iconSize: Dp,
    val text: String,
    val description: String = text,
)

/**
 * Compact turn-level footer rendered under every turn: local time
 * (`HH:mm:ss`, finished time for completed turns, start time otherwise)
 * and an outcome badge on the left; in/out, cache read, and speed on the
 * right. No duration, no copy button, no per-message footer.
 */
@Composable
fun ChatTurnFooter(
    summary: ChatTurnSummary,
    modifier: Modifier = Modifier,
) {
    val startedAt = summary.startedAt
    val finishedAt = summary.finishedAt
    // Completed turns show the finish time; non-completed turns show the
    // start time (mockup/rules: completed → end, otherwise → start).
    val time = remember(startedAt, finishedAt, summary.outcome) {
        val shownAt = if (summary.outcome == ChatTurnOutcome.Completed) {
            finishedAt ?: startedAt
        } else {
            startedAt ?: finishedAt
        }
        formatChatTime(shownAt)
    }
    val showOutcome = summary.outcome != ChatTurnOutcome.Completed
    val outcomeLabel = if (showOutcome) {
        when (summary.outcome) {
            ChatTurnOutcome.Completed -> stringResource(R.string.completed)
            ChatTurnOutcome.Cancelled -> stringResource(R.string.cancelled)
            ChatTurnOutcome.Interrupted -> stringResource(R.string.interrupted)
            ChatTurnOutcome.Failed -> stringResource(R.string.failed)
        }
    } else {
        null
    }
    val outcomeColor = if (summary.outcome == ChatTurnOutcome.Failed) {
        MaterialTheme.colorScheme.error
    } else {
        MaterialTheme.colorScheme.onSurfaceVariant
    }
    val spacing = LocalAragentSpacingTokens.current
    val density = LocalDensity.current
    val fontWeightAdjustment = systemFontWeightAdjustment()
    val measurer = rememberTextMeasurer()
    val metricsScrollState = rememberScrollState()
    val placeholder = stringResource(R.string.chat_metrics_placeholder)
    val metricStyle = MaterialTheme.typography.labelSmall.tnum
    val timeStyle = MaterialTheme.typography.labelSmall.tnum
    val outcomeStyle = MaterialTheme.typography.labelSmall.copy(
        fontWeight = normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment),
    )
    val tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha75)
    val iconSm = LocalAragentDimensTokens.current.iconSm
    val cacheIconSize = CACHE_ICON_DP.dp
    val segmentsByKey = buildMap<String, TurnMetricSegment> {
        messagePromptTokens(summary.tokensIn)?.let { prompt ->
            put(
                "in",
                TurnMetricSegment(
                    key = "in",
                    icon = AragentIcons.Outlined.ArrowUpward,
                    iconSize = iconSm,
                    text = formatTokens(prompt),
                    description = stringResource(R.string.chat_metrics_in, formatTokens(prompt)),
                ),
            )
            put(
                "out",
                TurnMetricSegment(
                    key = "out",
                    icon = AragentIcons.Outlined.ArrowDownward,
                    iconSize = iconSm,
                    text = formatTokens(summary.tokensOut ?: 0L),
                    description = stringResource(
                        R.string.chat_metrics_out,
                        summary.tokensOut?.let(::formatTokens) ?: placeholder,
                    ),
                ),
            )
        }
        turnFooterCacheRead(summary)?.let { cacheRead ->
            val formatted = formatTokens(cacheRead)
            put(
                "cache",
                TurnMetricSegment(
                    key = "cache",
                    icon = AragentIcons.Outlined.FloppyDisk,
                    iconSize = cacheIconSize,
                    text = formatted,
                    description = stringResource(R.string.chat_metrics_cache_read, formatted),
                ),
            )
        }
        turnFooterRate(summary.tokensOut, summary.requestDurationMs)?.let { rate ->
            val speed = stringResource(R.string.chat_metrics_rate, formatRate(rate))
            put(
                SPEED_SEGMENT_KEY,
                TurnMetricSegment(
                    key = SPEED_SEGMENT_KEY,
                    icon = null,
                    iconSize = 0.dp,
                    text = speed,
                    description = speed,
                ),
            )
        }
    }
    val orderedKeys = turnFooterCollapsedSegmentKeys(summary).filter { it in segmentsByKey }
    if (time == null && outcomeLabel == null && orderedKeys.isEmpty()) return

    BoxWithConstraints(
        modifier = modifier
            .fillMaxWidth()
            // Top=0 (user QA round 2: void above the footer is Lazy
            // spacedBy alone). Bottom=md kept (user decision on review
            // nits: the xs bottom variant shrank the tap target).
            .padding(top = 0.dp, bottom = spacing.md),
    ) {
        val gapPx = with(density) { spacing.sm.roundToPx() }
        val leftInnerGapPx = with(density) { spacing.dense.roundToPx() }
        val iconGapPx = with(density) { spacing.xxs.roundToPx() }
        val outcomeWidthPx = outcomeLabel?.let {
            measurer.measure(it, outcomeStyle, maxLines = 1, softWrap = false).size.width
        } ?: 0
        val timeWidthPx = time?.let {
            measurer.measure(it, timeStyle, maxLines = 1, softWrap = false).size.width
        } ?: 0
        val leftWidthPx = outcomeWidthPx + timeWidthPx +
            if (outcomeWidthPx > 0 && timeWidthPx > 0) leftInnerGapPx else 0
        val segmentWidths = orderedKeys.associateWith { key ->
            val segment = segmentsByKey.getValue(key)
            val textWidthPx = measurer.measure(
                segment.text,
                metricStyle,
                maxLines = 1,
                softWrap = false,
            ).size.width
            val iconWidthPx = if (segment.icon != null) {
                with(density) { segment.iconSize.roundToPx() } + iconGapPx
            } else {
                0
            }
            iconWidthPx + textWidthPx
        }
        val metricsAvailablePx = (
            constraints.maxWidth - leftWidthPx - if (leftWidthPx > 0) gapPx else 0
            ).coerceAtLeast(0)
        val visibleKeys = selectTurnFooterSegmentKeys(
            keys = orderedKeys,
            widthsPx = segmentWidths,
            availableWidthPx = metricsAvailablePx,
            gapPx = gapPx,
        )
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(spacing.sm),
        ) {
            if (outcomeLabel != null || time != null) {
                // Left: clock time first, then outcome (non-completed only),
                // at intrinsic width — never ellipsized or compressed.
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(spacing.dense),
                ) {
                    if (time != null) {
                        Text(
                            text = time,
                            style = timeStyle,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            softWrap = false,
                        )
                    }
                    if (outcomeLabel != null) {
                        Text(
                            text = outcomeLabel,
                            style = outcomeStyle,
                            color = outcomeColor,
                            maxLines = 1,
                            softWrap = false,
                        )
                    }
                }
            }
            if (visibleKeys.isNotEmpty()) {
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .semantics(mergeDescendants = true) {
                            contentDescription = visibleKeys.joinToString(", ") { key ->
                                segmentsByKey.getValue(key).description
                            }
                        },
                    contentAlignment = Alignment.CenterEnd,
                ) {
                    Row(
                        modifier = Modifier.horizontalScroll(metricsScrollState),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(spacing.sm),
                    ) {
                        visibleKeys.forEach { key ->
                            val segment = segmentsByKey.getValue(key)
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
                            ) {
                                if (segment.icon != null) {
                                    Icon(
                                        imageVector = segment.icon,
                                        contentDescription = null,
                                        tint = tint,
                                        modifier = Modifier.size(segment.iconSize),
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
        }
    }
}
