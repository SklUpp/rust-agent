package dev.aragent.core.chatui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.formatCompactCount
import dev.aragent.core.ui.tnum
import kotlin.math.abs
import kotlin.math.roundToInt

private val CONTEXT_USED_POPUP_MAX_WIDTH = 340.dp
private val CONTEXT_USED_POPUP_MAX_HEIGHT = 520.dp
private val CONTEXT_USED_POPUP_SHADOW_ELEVATION = 6.dp
private val CONTEXT_USED_TREEMAP_HEIGHT = 144.dp
private val CONTEXT_USED_CHART_HEIGHT = 72.dp
private val CONTEXT_USED_LEGEND_DOT_SIZE = 8.dp
private val CONTEXT_USED_ROW_BAR_HEIGHT = 4.dp
private const val CONTEXT_USED_CHART_BAR_WIDTH_FRACTION = 0.72f
private const val CONTEXT_USED_CHART_SERIES_GAP_FRACTION = 0.08f
private const val CONTEXT_USED_SERIES_COUNT = 3
private const val CONTEXT_USED_PERCENT_SCALE = 100.0
private const val CONTEXT_USED_PERCENT_MAX = 100

/** Plain UI mirror of the engine context breakdown. Negative token values
 *  clamp to zero; a zero total yields no slices. */
@Immutable
data class ContextUsedBreakdown(
    val system: Long = 0L,
    val tools: Long = 0L,
    val conversation: Long = 0L,
    val toolResults: Long = 0L,
    val summary: Long = 0L,
)

/** Per-turn token usage mapped from `TurnSummary.usage`. [cacheReadTokens]
 *  feeds the chart's Cache series; it is never counted as newly added
 *  context (Added = fresh input + output). */
@Immutable
data class ContextTurnUsage(
    val turnId: String = "",
    val startedAt: Long = 0L,
    val inputTokens: Long? = null,
    val outputTokens: Long? = null,
    val cacheReadTokens: Long? = null,
)

internal enum class ContextUsedGroup(val labelRes: Int) {
    Session(R.string.context_used_section_session),
    SetupRules(R.string.context_used_section_setup_rules),
}

internal enum class ContextUsedCategory(
    val group: ContextUsedGroup,
    val labelRes: Int,
) {
    System(ContextUsedGroup.SetupRules, R.string.context_used_category_system),
    Tools(ContextUsedGroup.SetupRules, R.string.context_used_category_tools),
    Conversation(ContextUsedGroup.Session, R.string.context_used_category_conversation),
    ToolResults(ContextUsedGroup.Session, R.string.context_used_category_tool_results),
    Summary(ContextUsedGroup.Session, R.string.context_used_category_summary),
}

internal data class ContextUsedSlice(
    val category: ContextUsedCategory,
    val tokens: Long,
)

internal data class ContextUsedTreemapCell(
    val category: ContextUsedCategory,
    val tokens: Long,
    val left: Float,
    val top: Float,
    val width: Float,
    val height: Float,
)

private data class ContextUsedTreemapTask(
    val slices: List<ContextUsedSlice>,
    val left: Float,
    val top: Float,
    val width: Float,
    val height: Float,
)

internal data class ContextAddedBar(
    val turnId: String,
    val startedAt: Long,
    val addedTokens: Long,
    val totalTokens: Long,
    val cacheTokens: Long,
    val addedFraction: Float,
    val totalFraction: Float,
    val cacheFraction: Float,
)

/** Non-zero breakdown slices in category order after clamping negatives. */
internal fun contextUsedSlices(breakdown: ContextUsedBreakdown): List<ContextUsedSlice> {
    val parts = listOf(
        ContextUsedCategory.System to breakdown.system.coerceAtLeast(0L),
        ContextUsedCategory.Tools to breakdown.tools.coerceAtLeast(0L),
        ContextUsedCategory.Conversation to breakdown.conversation.coerceAtLeast(0L),
        ContextUsedCategory.ToolResults to breakdown.toolResults.coerceAtLeast(0L),
        ContextUsedCategory.Summary to breakdown.summary.coerceAtLeast(0L),
    ).filter { it.second > 0L }
    return parts.map { (category, tokens) -> ContextUsedSlice(category, tokens) }
}

/** Area-proportional treemap cells for [slices] in a [width] x [height] box.
 *  Cells stay inside the box, never overlap, and cover it completely when
 *  at least one slice has positive tokens. */
internal fun contextUsedTreemapCells(
    slices: List<ContextUsedSlice>,
    width: Float,
    height: Float,
): List<ContextUsedTreemapCell> {
    val items = if (width > 0f && height > 0f) {
        slices.filter { it.tokens > 0L }.sortedByDescending { it.tokens }
    } else {
        emptyList()
    }
    if (items.isEmpty()) return emptyList()
    val cells = ArrayList<ContextUsedTreemapCell>(items.size)
    layoutContextTreemap(
        ContextUsedTreemapTask(slices = items, left = 0f, top = 0f, width = width, height = height),
        cells,
    )
    return cells
}

private fun layoutContextTreemap(
    task: ContextUsedTreemapTask,
    cells: MutableList<ContextUsedTreemapCell>,
) {
    if (task.slices.size == 1) {
        val only = task.slices[0]
        cells.add(
            ContextUsedTreemapCell(only.category, only.tokens, task.left, task.top, task.width, task.height),
        )
        return
    }
    val total = task.slices.sumOf { it.tokens.toDouble() }
    var splitIndex = 1
    var bestBalance = Double.MAX_VALUE
    var prefix = 0.0
    for (index in 1 until task.slices.size) {
        prefix += task.slices[index - 1].tokens.toDouble()
        val balance = abs(prefix - (total - prefix))
        if (balance < bestBalance) {
            bestBalance = balance
            splitIndex = index
        }
    }
    val first = task.slices.subList(0, splitIndex)
    val second = task.slices.subList(splitIndex, task.slices.size)
    val fraction = (first.sumOf { it.tokens.toDouble() } / total).toFloat().coerceIn(0f, 1f)
    if (task.width >= task.height) {
        val firstWidth = task.width * fraction
        layoutContextTreemap(
            ContextUsedTreemapTask(first, task.left, task.top, firstWidth, task.height),
            cells,
        )
        layoutContextTreemap(
            ContextUsedTreemapTask(second, task.left + firstWidth, task.top, task.width - firstWidth, task.height),
            cells,
        )
    } else {
        val firstHeight = task.height * fraction
        layoutContextTreemap(
            ContextUsedTreemapTask(first, task.left, task.top, task.width, firstHeight),
            cells,
        )
        layoutContextTreemap(
            ContextUsedTreemapTask(second, task.left, task.top + firstHeight, task.width, task.height - firstHeight),
            cells,
        )
    }
}

/** Chronological per-turn context series from usage. Added is fresh input
 *  plus output tokens; Total is the cumulative sum of Added through that
 *  turn; Cache is the provider's cache-read tokens for the turn. Bars are
 *  scaled together to the largest value across all series. */
internal fun contextAddedBars(usages: List<ContextTurnUsage>): List<ContextAddedBar> {
    val added = usages.mapNotNull { usage ->
        val tokens = (usage.inputTokens ?: 0L).coerceAtLeast(0L) +
            (usage.outputTokens ?: 0L).coerceAtLeast(0L)
        if (tokens > 0L) usage to tokens else null
    }.sortedBy { it.first.startedAt }
    if (added.isEmpty()) return emptyList()
    var cumulative = 0L
    val points = added.map { (usage, tokens) ->
        cumulative += tokens
        ContextAddedBar(
            turnId = usage.turnId,
            startedAt = usage.startedAt,
            addedTokens = tokens,
            totalTokens = cumulative,
            cacheTokens = (usage.cacheReadTokens ?: 0L).coerceAtLeast(0L),
            addedFraction = 0f,
            totalFraction = 0f,
            cacheFraction = 0f,
        )
    }
    val maxTokens = points.maxOf { bar ->
        maxOf(bar.addedTokens, maxOf(bar.totalTokens, bar.cacheTokens))
    }.toDouble()
    return points.map { bar ->
        bar.copy(
            addedFraction = (bar.addedTokens / maxTokens).toFloat().coerceIn(0f, 1f),
            totalFraction = (bar.totalTokens / maxTokens).toFloat().coerceIn(0f, 1f),
            cacheFraction = (bar.cacheTokens / maxTokens).toFloat().coerceIn(0f, 1f),
        )
    }
}

/** Anchored context-usage popup: breakdown treemap, per-turn `Added over time`
 *  chart, and the grouped Session / Setup & rules lists. */
@Composable
@Suppress("FunctionNaming")
fun ContextUsedPopup(
    expanded: Boolean,
    onDismissRequest: () -> Unit,
    breakdown: ContextUsedBreakdown?,
    turnUsages: List<ContextTurnUsage>,
    modifier: Modifier = Modifier,
) {
    if (!expanded) return
    Popup(
        alignment = Alignment.TopEnd,
        onDismissRequest = onDismissRequest,
        properties = PopupProperties(focusable = true),
    ) {
        ContextUsedPopupSurface(
            breakdown = breakdown,
            turnUsages = turnUsages,
            onDismissRequest = onDismissRequest,
            modifier = modifier,
        )
    }
}

@Composable
@Suppress("FunctionNaming")
private fun ContextUsedPopupSurface(
    breakdown: ContextUsedBreakdown?,
    turnUsages: List<ContextTurnUsage>,
    onDismissRequest: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    val slices = remember(breakdown) { breakdown?.let(::contextUsedSlices).orEmpty() }
    Surface(
        modifier = modifier
            .widthIn(max = CONTEXT_USED_POPUP_MAX_WIDTH)
            .fillMaxWidth()
            .heightIn(max = CONTEXT_USED_POPUP_MAX_HEIGHT),
        shape = MaterialTheme.shapes.medium,
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        shadowElevation = CONTEXT_USED_POPUP_SHADOW_ELEVATION,
    ) {
        Column(
            modifier = Modifier
                .verticalScroll(rememberScrollState())
                .padding(spacing.md),
            verticalArrangement = Arrangement.spacedBy(spacing.sm),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.context_used_title),
                    style = MaterialTheme.typography.titleMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.weight(1f),
                )
                IconButton(
                    onClick = onDismissRequest,
                    modifier = Modifier
                        .minimumInteractiveComponentSize()
                        .size(dimens.touchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = stringResource(R.string.context_used_close),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(dimens.iconMd),
                    )
                }
            }
            ContextTreemapSection(slices = slices)
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            ContextAddedChartSection(turnUsages = turnUsages)
            if (slices.isNotEmpty()) {
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                ContextUsageListsSection(slices = slices)
            }
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun ContextTreemapSection(
    slices: List<ContextUsedSlice>,
    modifier: Modifier = Modifier,
) {
    val spacing = LocalAragentSpacingTokens.current
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        if (slices.isEmpty()) {
            Text(
                text = stringResource(R.string.context_used_no_breakdown),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        } else {
            val parts = ArrayList<String>(slices.size)
            for (slice in slices) {
                parts.add(
                    "${stringResource(slice.category.labelRes)} ${formatCompactCount(slice.tokens)}",
                )
            }
            val description = parts.joinToString(" · ")
            BoxWithConstraints(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(CONTEXT_USED_TREEMAP_HEIGHT)
                    .clip(MaterialTheme.shapes.small)
                    .semantics { contentDescription = description },
            ) {
                val cells = remember(slices, maxWidth, maxHeight) {
                    contextUsedTreemapCells(slices, maxWidth.value, maxHeight.value)
                }
                for (cell in cells) {
                    val color = contextCategoryColor(cell.category)
                    Box(
                        modifier = Modifier
                            .offset(x = cell.left.dp, y = cell.top.dp)
                            .size(width = cell.width.dp, height = cell.height.dp)
                            .background(color),
                    )
                }
            }
            Text(
                text = stringResource(R.string.context_used_treemap_scaling_footnote),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun ContextAddedChartSection(
    turnUsages: List<ContextTurnUsage>,
    modifier: Modifier = Modifier,
) {
    val spacing = LocalAragentSpacingTokens.current
    val bars = remember(turnUsages) { contextAddedBars(turnUsages) }
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        Text(
            text = stringResource(R.string.context_used_added_over_time),
            style = MaterialTheme.typography.titleSmall,
            color = MaterialTheme.colorScheme.onSurface,
        )
        if (bars.isEmpty()) {
            Text(
                text = stringResource(R.string.context_used_no_activity),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        } else {
            ContextAddedChartBody(bars = bars)
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun ContextAddedChartBody(bars: List<ContextAddedBar>) {
    val spacing = LocalAragentSpacingTokens.current
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    val legend = listOf(
        MaterialTheme.colorScheme.onSurface to stringResource(R.string.context_used_series_added),
        MaterialTheme.colorScheme.outlineVariant to stringResource(R.string.context_used_series_total),
        MaterialTheme.colorScheme.surfaceContainerHigh to stringResource(R.string.context_used_series_cache),
    )
    val values = bars.joinToString(" · ") { bar ->
        listOf(bar.addedTokens, bar.totalTokens, bar.cacheTokens)
            .joinToString("/") { formatCompactCount(it) }
    }
    val description = stringResource(R.string.context_used_chart_description, values)
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(spacing.sm)) {
        for ((color, label) in legend) {
            Row(
                Modifier.align(Alignment.CenterVertically),
                horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
            ) {
                Box(
                    Modifier.size(CONTEXT_USED_LEGEND_DOT_SIZE).clip(CircleShape)
                        .background(color).align(Alignment.CenterVertically),
                )
                Text(label, style = MaterialTheme.typography.labelSmall, color = muted)
            }
        }
    }
    Canvas(
        Modifier.fillMaxWidth().height(CONTEXT_USED_CHART_HEIGHT)
            .semantics { contentDescription = description },
    ) {
        if (size.width <= 0f || size.height <= 0f) return@Canvas
        val slot = size.width / bars.size.toFloat()
        val groupWidth = slot * CONTEXT_USED_CHART_BAR_WIDTH_FRACTION
        val innerGap = groupWidth * CONTEXT_USED_CHART_SERIES_GAP_FRACTION
        val barWidth = (groupWidth - innerGap * (CONTEXT_USED_SERIES_COUNT - 1)) /
            CONTEXT_USED_SERIES_COUNT.toFloat()
        val step = barWidth + innerGap
        for (index in bars.indices) {
            val bar = bars[index]
            val left = index * slot + (slot - groupWidth) / 2f
            for (series in legend.indices) {
                val fraction = when (series) {
                    0 -> bar.addedFraction
                    1 -> bar.totalFraction
                    else -> bar.cacheFraction
                }
                val height = size.height * fraction
                drawRect(
                    legend[series].first,
                    Offset(left + series * step, size.height - height),
                    Size(barWidth, height),
                )
            }
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun ContextUsageListsSection(
    slices: List<ContextUsedSlice>,
    modifier: Modifier = Modifier,
) {
    val spacing = LocalAragentSpacingTokens.current
    val totalTokens = slices.sumOf { it.tokens }.coerceAtLeast(1L)
    val maxTokens = slices.maxOfOrNull { it.tokens.coerceAtLeast(1L) } ?: 1L
    val onSurface = MaterialTheme.colorScheme.onSurface
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    val titleStyle = MaterialTheme.typography.titleSmall
    val tnumStyle = MaterialTheme.typography.bodySmall.tnum
    val labelStyle = MaterialTheme.typography.bodySmall
    val track = MaterialTheme.colorScheme.surfaceContainerHighest
    val percentRes = R.string.context_used_row_percent
    val barHeight = CONTEXT_USED_ROW_BAR_HEIGHT
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        for (group in ContextUsedGroup.entries) {
            val groupSlices = slices.filter { it.category.group == group }
            if (groupSlices.isEmpty()) continue
            Column(verticalArrangement = Arrangement.spacedBy(spacing.xxs)) {
                Text(stringResource(group.labelRes), style = titleStyle, color = onSurface)
                for (slice in groupSlices) {
                    val dotColor = contextCategoryColor(slice.category)
                    val fraction = (slice.tokens.toDouble() / maxTokens.toDouble()).toFloat().coerceIn(0f, 1f)
                    val percent = ((slice.tokens.toDouble() / totalTokens.toDouble()) * CONTEXT_USED_PERCENT_SCALE)
                        .roundToInt().coerceIn(0, CONTEXT_USED_PERCENT_MAX)
                    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(spacing.xxs)) {
                        Row(
                            Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(spacing.xs),
                        ) {
                            Box(Modifier.size(CONTEXT_USED_LEGEND_DOT_SIZE).clip(CircleShape).background(dotColor))
                            Text(
                                text = stringResource(slice.category.labelRes),
                                style = labelStyle,
                                color = muted,
                                modifier = Modifier.weight(1f),
                            )
                            Text(formatCompactCount(slice.tokens), style = tnumStyle, color = muted)
                            Text(stringResource(percentRes, percent), style = tnumStyle, color = muted)
                        }
                        Box(
                            Modifier.fillMaxWidth().height(barHeight)
                                .clip(MaterialTheme.shapes.extraSmall).background(track),
                        ) {
                            Box(Modifier.fillMaxWidth(fraction).height(barHeight).background(dotColor))
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun contextCategoryColor(category: ContextUsedCategory): Color = when (category) {
    ContextUsedCategory.System -> MaterialTheme.colorScheme.onSurfaceVariant
    ContextUsedCategory.Tools -> LocalStatusColors.current.info
    ContextUsedCategory.Conversation -> MaterialTheme.colorScheme.primary
    ContextUsedCategory.ToolResults -> LocalStatusColors.current.warning
    ContextUsedCategory.Summary -> MaterialTheme.colorScheme.tertiary
}
