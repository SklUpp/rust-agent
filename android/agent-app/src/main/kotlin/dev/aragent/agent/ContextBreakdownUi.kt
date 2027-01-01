package dev.aragent.agent

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.formatCompactCount
import dev.aragent.core.ui.tnum

internal enum class ContextBreakdownCategory {
    System,
    Tools,
    Conversation,
    ToolResults,
    Summary,
}

internal data class ContextBreakdownSlice(
    val category: ContextBreakdownCategory,
    val tokens: Long,
    val fraction: Float,
)

private val CONTEXT_BREAKDOWN_LEGEND_DOT_SIZE = 8.dp
private val CONTEXT_BREAKDOWN_DEFAULT_BAR_HEIGHT = 6.dp
private const val CONTEXT_BREAKDOWN_BAR_CORNER_PERCENT = 50

/** Normalized non-zero slices of the estimated context breakdown. Negative
 *  inputs clamp to zero; a zero total returns an empty list so callers never
 *  divide by zero or paint NaN segment widths. */
internal fun contextBreakdownSlices(breakdown: ContextBreakdown): List<ContextBreakdownSlice> {
    val parts = listOf(
        ContextBreakdownCategory.System to breakdown.system.coerceAtLeast(0L),
        ContextBreakdownCategory.Tools to breakdown.tools.coerceAtLeast(0L),
        ContextBreakdownCategory.Conversation to breakdown.conversation.coerceAtLeast(0L),
        ContextBreakdownCategory.ToolResults to breakdown.toolResults.coerceAtLeast(0L),
        ContextBreakdownCategory.Summary to breakdown.summary.coerceAtLeast(0L),
    )
    val total = parts.sumOf { it.second }
    if (total <= 0L) return emptyList()
    return parts.filter { it.second > 0L }.map { (category, tokens) ->
        ContextBreakdownSlice(category, tokens, tokens.toFloat() / total.toFloat())
    }
}

@Composable
private fun contextBreakdownLabel(category: ContextBreakdownCategory): String = when (category) {
    ContextBreakdownCategory.System -> stringResource(R.string.context_breakdown_system)
    ContextBreakdownCategory.Tools -> stringResource(R.string.context_breakdown_tools)
    ContextBreakdownCategory.Conversation -> stringResource(R.string.context_breakdown_conversation)
    ContextBreakdownCategory.ToolResults -> stringResource(R.string.context_breakdown_tool_results)
    ContextBreakdownCategory.Summary -> stringResource(R.string.context_breakdown_summary)
}

@Composable
internal fun contextBreakdownColor(category: ContextBreakdownCategory): Color = when (category) {
    ContextBreakdownCategory.System -> MaterialTheme.colorScheme.onSurfaceVariant
    ContextBreakdownCategory.Tools -> LocalStatusColors.current.info
    ContextBreakdownCategory.Conversation -> MaterialTheme.colorScheme.primary
    ContextBreakdownCategory.ToolResults -> LocalStatusColors.current.warning
    ContextBreakdownCategory.Summary -> MaterialTheme.colorScheme.tertiary
}

/** Accessible legend text for the estimated breakdown: `~estimate: ...`. */
@Composable
internal fun contextBreakdownDescription(breakdown: ContextBreakdown): String {
    val slices = remember(breakdown) { contextBreakdownSlices(breakdown) }
    val estimated = stringResource(R.string.context_breakdown_estimated)
    val parts = ArrayList<String>(slices.size)
    for (slice in slices) {
        parts.add("${contextBreakdownLabel(slice.category)} ${formatCompactCount(slice.tokens)}")
    }
    return if (parts.isEmpty()) estimated else "$estimated: ${parts.joinToString(" · ")}"
}

@Composable
@Suppress("FunctionNaming")
private fun ContextBreakdownBar(
    slices: List<ContextBreakdownSlice>,
    description: String,
    barHeight: Dp,
    modifier: Modifier = Modifier,
) {
    val trackColor = MaterialTheme.colorScheme.surfaceVariant
    Row(
        modifier = modifier
            .fillMaxWidth()
            .height(barHeight)
            .clip(RoundedCornerShape(percent = CONTEXT_BREAKDOWN_BAR_CORNER_PERCENT))
            .background(trackColor)
            .semantics { contentDescription = description },
        horizontalArrangement = Arrangement.Start,
    ) {
        for (slice in slices) {
            val color = contextBreakdownColor(slice.category)
            Box(
                modifier = Modifier
                    .weight(slice.fraction)
                    .fillMaxHeight()
                    .background(color),
            )
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun ContextBreakdownLegend(slices: List<ContextBreakdownSlice>) {
    Column(
        verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
    ) {
        Text(
            text = stringResource(R.string.context_breakdown_estimated),
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        for (slice in slices) {
            val color = contextBreakdownColor(slice.category)
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
            ) {
                Box(
                    modifier = Modifier
                        .size(CONTEXT_BREAKDOWN_LEGEND_DOT_SIZE)
                        .clip(CircleShape)
                        .background(color),
                )
                Text(
                    text = contextBreakdownLabel(slice.category),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = formatCompactCount(slice.tokens),
                    style = MaterialTheme.typography.labelSmall.tnum,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

/** Segmented share bar plus optional legend for the estimated context
 *  breakdown; the authoritative `used_tokens`/percent stay untouched. */
@Composable
@Suppress("FunctionNaming")
internal fun ContextBreakdownMeter(
    breakdown: ContextBreakdown,
    modifier: Modifier = Modifier,
    barHeight: Dp = CONTEXT_BREAKDOWN_DEFAULT_BAR_HEIGHT,
    showLegend: Boolean = true,
) {
    val slices = remember(breakdown) { contextBreakdownSlices(breakdown) }
    val description = contextBreakdownDescription(breakdown)
    Column(
        modifier = modifier,
        verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
    ) {
        ContextBreakdownBar(
            slices = slices,
            description = description,
            barHeight = barHeight,
        )
        if (showLegend && slices.isNotEmpty()) {
            ContextBreakdownLegend(slices)
        }
    }
}
