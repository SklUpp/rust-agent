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
import dev.aragent.core.ui.tnum

/** Milliseconds per second for the turn speed metric. */
private const val TURN_FOOTER_MS_PER_SECOND = 1_000.0

/** Minimum output tokens before a turn speed is meaningful. */
private const val TURN_FOOTER_MIN_RATE_TOKENS = 5L

/** Minimum decode/request duration before a turn speed is meaningful. */
private const val TURN_FOOTER_MIN_RATE_DURATION_MS = 100L

/** Segment key for the turn output speed; hidden first under width pressure. */
private const val SPEED_SEGMENT_KEY = "speed"

/** Fixed 12dp cache icon size. */
private const val CACHE_ICON_DP = 12

/** Fixed 13dp speed icon size. */
private const val SPEED_ICON_DP = 13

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
    /** Backend turn id (empty for purely local legacy summaries);
     *  pending-config badges anchor to the footer carrying it. */
    val turnId: String = "",
    val startedAt: Long? = null,
    val finishedAt: Long? = null,
    val hasAssistant: Boolean = false,
    val tokensIn: Long? = null,
    val tokensOut: Long? = null,
    val cacheRead: Long? = null,
    /** Sum of per-request stream durations (ms) in this turn. */
    val requestDurationMs: Long? = null,
    /** Provider-native or engine-measured decode span (ms), summed per
     *  turn; preferred denominator for footer throughput when present. */
    val generationMs: Long? = null,
    /** Output tokens belonging to assistant requests that reported a
     *  timed decode span; keeps untimed/tool-step tokens out of the
     *  footer's tok/s numerator. */
    val timedTokensOut: Long? = null,
    /** Decode span (ms) of just the timed requests covered by
     *  [timedTokensOut]; null falls back to [generationMs]. */
    val timedGenerationMs: Long? = null,
    /** Provider-reported cost summed over requests that reported one. */
    val cost: Double? = null,
    val premiumRequests: Long? = null,
    val outcome: ChatTurnOutcome = ChatTurnOutcome.Completed,
)

/** Timestamp shown on the left: finish time for completed turns, start
 *  time otherwise (falling back to whichever exists). */
internal fun turnFooterShownTimestamp(summary: ChatTurnSummary): Long? =
    if (summary.outcome == ChatTurnOutcome.Completed) {
        summary.finishedAt ?: summary.startedAt
    } else {
        summary.startedAt ?: summary.finishedAt
    }

/** Left-side clock label: time only (plan 2.1), never an outcome badge. */
internal fun turnFooterTimeLabel(
    summary: ChatTurnSummary,
    formatTime: (Long?) -> String?,
): String? = formatTime(turnFooterShownTimestamp(summary))

/** Backend-reported turn cache-read value, straight from the summary
 *  (never locally summed); null when absent or non-positive. */
internal fun turnFooterCacheRead(summary: ChatTurnSummary): Long? =
    summary.cacheRead?.takeIf { it > 0L }

/** Decode-span denominator preferred by the footer: provider-native or
 *  engine-measured generation time, else the summed request duration. */
internal fun turnFooterDurationMs(summary: ChatTurnSummary): Long? =
    summary.generationMs ?: summary.requestDurationMs

/** Speed rate: when timed assistant requests exist, count only their
 *  output tokens against their decode span; otherwise use legacy
 *  turn-wide numbers. */
internal fun turnFooterSpeedRate(summary: ChatTurnSummary): Double? {
    val timedSpan = summary.timedGenerationMs
    val timedTokens = summary.timedTokensOut
    val tokens = if (timedSpan != null && timedTokens != null) timedTokens else summary.tokensOut
    val duration = if (timedSpan != null && timedTokens != null) timedSpan else turnFooterDurationMs(summary)
    return turnFooterRate(tokens, duration)
}

/** Turn output speed (tok/s): `tokensOut * 1000 / durationMs`, null when
 *  either input is absent or below the meaningful-rate floors
 *  (fewer than 5 output tokens or under 100ms). */
internal fun turnFooterRate(tokensOut: Long?, durationMs: Long?): Double? {
    val out = tokensOut
    val duration = durationMs
    return if (out == null || duration == null) {
        null
    } else if (out < TURN_FOOTER_MIN_RATE_TOKENS || duration < TURN_FOOTER_MIN_RATE_DURATION_MS) {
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
    if (turnFooterSpeedRate(summary) != null) {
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
 * only on the left; icon metric segments (`↑in`, `↓out`, cache icon,
 * speed) with air spacing on the right (design §12: no middot glyphs in
 * footers, icons instead of words). No outcome badge, no duration,
 * no copy button, no per-message footer.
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
        turnFooterTimeLabel(summary, ::formatChatTime)
    }
    val spacing = LocalAragentSpacingTokens.current
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer()
    val metricsScrollState = rememberScrollState()
    val placeholder = stringResource(R.string.chat_metrics_placeholder)
    val metricStyle = MaterialTheme.typography.labelSmall.tnum
    val timeStyle = MaterialTheme.typography.labelSmall.tnum
    val tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60)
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
        turnFooterSpeedRate(summary)?.let { rate ->
            // Bolt icon + bare number; unit only in description.
            val rateText = formatRate(rate)
            put(
                SPEED_SEGMENT_KEY,
                TurnMetricSegment(
                    key = SPEED_SEGMENT_KEY,
                    icon = AragentIcons.Outlined.BoltOutline,
                    iconSize = SPEED_ICON_DP.dp,
                    text = rateText,
                    description = stringResource(R.string.chat_metrics_rate, rateText),
                ),
            )
        }
    }
    val orderedKeys = turnFooterCollapsedSegmentKeys(summary).filter { it in segmentsByKey }
    if (time == null && orderedKeys.isEmpty()) return

    BoxWithConstraints(
        modifier = modifier
            .fillMaxWidth()
            // Top=0 (user QA round 2: void above the footer is Lazy
            // spacedBy alone). Bottom=xs per the follow-up narrow-gap
            // request: the row gap adds xs, so footer-to-answer air is
            // ~8dp instead of 16dp.
            .padding(top = 0.dp, bottom = spacing.xs),
    ) {
        val rowGapPx = with(density) { spacing.sm.roundToPx() }
        val itemGapPx = with(density) { spacing.sm.roundToPx() }
        val iconGapPx = with(density) { spacing.xxs.roundToPx() }
        val gapPx = itemGapPx
        val timeWidthPx = remember(time, timeStyle, measurer) {
            time?.let {
                measurer.measure(it, timeStyle, maxLines = 1, softWrap = false).size.width
            } ?: 0
        }
        val leftWidthPx = timeWidthPx
        val segmentWidths = remember(
            orderedKeys,
            segmentsByKey,
            metricStyle,
            measurer,
            density,
            iconGapPx,
        ) {
            orderedKeys.associateWith { key ->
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
        }
        val metricsAvailablePx = (
            constraints.maxWidth - leftWidthPx - if (leftWidthPx > 0) rowGapPx else 0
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
            if (time != null) {
                // Left: clock time only, at intrinsic width — never
                // ellipsized, compressed, or paired with an outcome badge.
                Text(
                    text = time,
                    style = timeStyle,
                    color = MaterialTheme.colorScheme.onSurfaceVariant.copy(
                        alpha = AragentAlpha.alpha60,
                    ),
                    maxLines = 1,
                    softWrap = false,
                )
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
                        visibleKeys.forEach { item ->
                            val segment = segmentsByKey.getValue(item)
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
