package dev.aragent.core.chatui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.formatCompactCount
import dev.aragent.core.ui.formatContextPercent
import dev.aragent.core.ui.popupBackdropScrim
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

/** Cap on charted turns (wave 2): the latest 30 bars of the window. */
private const val CONTEXT_USED_CHART_MAX_TURNS = 30

/** Card anchor offset below the status-bar inset (TopBar height zone). */
private val CONTEXT_USED_POPUP_TOP_OFFSET = 64.dp

/** Minimum treemap cell size (dp) for an in-cell label to render. */
private const val CONTEXT_USED_CELL_LABEL_MIN_WIDTH = 56f
private const val CONTEXT_USED_CELL_LABEL_MIN_HEIGHT = 26f
private const val CONTEXT_USED_CELL_TOKENS_MIN_HEIGHT = 42f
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

/** Chart series selectable in the tabbed per-turn chart (wave 2). */
internal enum class ContextChartSeries(val labelRes: Int) {
    Added(R.string.context_used_series_added),
    Total(R.string.context_used_series_total),
    Cache(R.string.context_used_series_cache),
}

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

/** Latest-[maxTurns] window of [bars] for the tabbed chart (wave 2). */
internal fun contextChartWindow(
    bars: List<ContextAddedBar>,
    maxTurns: Int = CONTEXT_USED_CHART_MAX_TURNS,
): List<ContextAddedBar> = bars.takeLast(maxTurns.coerceAtLeast(1))

/** Token value of [bar] in [series]. */
internal fun contextBarTokens(bar: ContextAddedBar, series: ContextChartSeries): Long = when (series) {
    ContextChartSeries.Added -> bar.addedTokens
    ContextChartSeries.Total -> bar.totalTokens
    ContextChartSeries.Cache -> bar.cacheTokens
}

/** Per-series fractions rescaled to the largest value of the SELECTED
 *  series inside [bars] (tabs exist so Added is not dwarfed by Total). */
internal fun contextChartFractions(
    bars: List<ContextAddedBar>,
    series: ContextChartSeries,
): List<Float> {
    val peak = bars.maxOfOrNull { contextBarTokens(it, series) } ?: 0L
    if (peak <= 0L) return bars.map { 0f }
    return bars.map { (contextBarTokens(it, series).toDouble() / peak.toDouble()).toFloat() }
}

/** Index of the peak bar of [series] inside [bars], or -1 when empty. */
internal fun contextBarPeak(
    bars: List<ContextAddedBar>,
    series: ContextChartSeries,
): Int {
    var peakIndex = -1
    var peakValue = -1L
    bars.forEachIndexed { index, bar ->
        val value = contextBarTokens(bar, series)
        if (value > peakValue) {
            peakValue = value
            peakIndex = index
        }
    }
    return peakIndex
}

/** Token subtotal of one breakdown group across [slices] (wave 2). */
internal fun contextGroupSubtotal(
    slices: List<ContextUsedSlice>,
    group: ContextUsedGroup,
): Long = slices.filter { it.category.group == group }.sumOf { it.tokens }

/** Anchored context-usage popup (wave 2): a full-screen Dialog with a
 *  clickable backdrop scrim; the card anchors at the top-end under the
 *  TopBar. Breakdown treemap, tabbed per-turn chart, and the grouped
 *  Session / Setup & rules lists follow the header total. */
@Composable
@Suppress("FunctionNaming")
fun ContextUsedPopup(
    expanded: Boolean,
    onDismissRequest: () -> Unit,
    breakdown: ContextUsedBreakdown?,
    turnUsages: List<ContextTurnUsage>,
    providerTotalTokens: Long? = null,
    providerPercent: Int? = null,
    modifier: Modifier = Modifier,
) {
    if (!expanded) return
    val spacing = LocalAragentSpacingTokens.current
    val scrim = popupBackdropScrim(
        background = MaterialTheme.colorScheme.background,
        scrim = MaterialTheme.colorScheme.scrim,
    )
    val topInset = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
    Dialog(
        onDismissRequest = onDismissRequest,
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            decorFitsSystemWindows = false,
        ),
    ) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(scrim)
                .clickable(
                    interactionSource = remember { MutableInteractionSource() },
                    indication = null,
                ) { onDismissRequest() },
        ) {
            ContextUsedPopupSurface(
                breakdown = breakdown,
                turnUsages = turnUsages,
                providerTotalTokens = providerTotalTokens,
                providerPercent = providerPercent,
                onDismissRequest = onDismissRequest,
                modifier = modifier
                    .align(Alignment.TopEnd)
                    .padding(top = topInset + CONTEXT_USED_POPUP_TOP_OFFSET, end = spacing.md)
                    .clickable(
                        interactionSource = remember { MutableInteractionSource() },
                        indication = null,
                    ) { },
            )
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun ContextUsedPopupSurface(
    breakdown: ContextUsedBreakdown?,
    turnUsages: List<ContextTurnUsage>,
    providerTotalTokens: Long?,
    providerPercent: Int?,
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
                if (providerTotalTokens != null && providerTotalTokens > 0L) {
                    Text(
                        text = "${formatCompactCount(providerTotalTokens)} · " +
                            formatContextPercent(providerPercent ?: 0, providerTotalTokens),
                        style = MaterialTheme.typography.bodySmall.tnum,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        softWrap = false,
                        maxLines = 1,
                    )
                }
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
                // Wave 2: muted tonal containers with a thin 1dp frame
                // and in-cell labels sized by area (never empty slabs).
                val cellShape = MaterialTheme.shapes.small
                val cellBorder = MaterialTheme.colorScheme.outlineVariant
                for (cell in cells) {
                    val color = when (cell.category) {
                        ContextUsedCategory.System -> MaterialTheme.colorScheme.surfaceContainerHighest
                        ContextUsedCategory.Tools -> MaterialTheme.colorScheme.secondaryContainer
                        ContextUsedCategory.Conversation -> MaterialTheme.colorScheme.primaryContainer
                        ContextUsedCategory.ToolResults -> MaterialTheme.colorScheme.tertiaryContainer
                        ContextUsedCategory.Summary -> MaterialTheme.colorScheme.surfaceVariant
                    }
                    val showLabel = cell.width >= CONTEXT_USED_CELL_LABEL_MIN_WIDTH &&
                        cell.height >= CONTEXT_USED_CELL_LABEL_MIN_HEIGHT
                    Box(
                        modifier = Modifier
                            .offset(x = cell.left.dp, y = cell.top.dp)
                            .size(width = cell.width.dp, height = cell.height.dp)
                            .clip(cellShape)
                            .background(color, cellShape)
                            .border(1.dp, cellBorder, cellShape)
                            .padding(spacing.dense),
                    ) {
                        if (showLabel) {
                            Column {
                                Text(
                                    text = stringResource(cell.category.labelRes),
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurface,
                                    softWrap = false,
                                    maxLines = 1,
                                )
                                if (cell.height >= CONTEXT_USED_CELL_TOKENS_MIN_HEIGHT) {
                                    Text(
                                        text = formatCompactCount(cell.tokens),
                                        style = MaterialTheme.typography.labelSmall.tnum,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        softWrap = false,
                                        maxLines = 1,
                                    )
                                }
                            }
                        }
                    }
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
    var selected by remember { mutableStateOf(ContextChartSeries.Added) }
    val window = remember(bars) { contextChartWindow(bars) }
    val fractions = remember(window, selected) { contextChartFractions(window, selected) }
    val barColor = when (selected) {
        ContextChartSeries.Added -> MaterialTheme.colorScheme.onSurface
        ContextChartSeries.Total -> MaterialTheme.colorScheme.outlineVariant
        ContextChartSeries.Cache -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    val values = window.joinToString(" · ") { bar ->
        formatCompactCount(contextBarTokens(bar, selected))
    }
    val description = stringResource(R.string.context_used_chart_description, values)
    // Wave 2: three series tabs, one column per turn (latest 30), X axis
    // carries first / peak / last turn markers.
    Row(
        Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        for (series in ContextChartSeries.entries) {
            val isSelected = series == selected
            Box(
                modifier = Modifier
                    .clip(MaterialTheme.shapes.small)
                    .background(
                        if (isSelected) {
                            MaterialTheme.colorScheme.primaryContainer
                        } else {
                            MaterialTheme.colorScheme.surfaceContainerHigh
                        },
                        MaterialTheme.shapes.small,
                    )
                    .clickable { selected = series }
                    .semantics {
                        role = Role.Tab
                        selected = isSelected
                    }
                    .heightIn(min = 40.dp)
                    .padding(horizontal = spacing.sm, vertical = spacing.xs),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = stringResource(series.labelRes),
                    style = MaterialTheme.typography.labelMedium.tnum,
                    color = if (isSelected) {
                        MaterialTheme.colorScheme.onPrimaryContainer
                    } else {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    },
                    softWrap = false,
                    maxLines = 1,
                )
            }
        }
    }
    Canvas(
        Modifier.fillMaxWidth().height(CONTEXT_USED_CHART_HEIGHT)
            .semantics { contentDescription = description },
    ) {
        if (size.width <= 0f || size.height <= 0f || window.isEmpty()) return@Canvas
        val slot = size.width / window.size.toFloat()
        val barWidth = slot * CONTEXT_USED_CHART_BAR_WIDTH_FRACTION
        for (index in window.indices) {
            val fraction = fractions.getOrElse(index) { 0f }
            val height = size.height * fraction.coerceIn(0f, 1f)
            drawRect(
                barColor,
                Offset(index * slot + (slot - barWidth) / 2f, size.height - height),
                Size(barWidth, height),
            )
        }
    }
    val peakIndex = contextBarPeak(window, selected)
    val axisTextStyle = MaterialTheme.typography.labelSmall.tnum
    val axisColor = MaterialTheme.colorScheme.onSurfaceVariant
    Row(
        Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(text = "#1", style = axisTextStyle, color = axisColor, softWrap = false)
        if (peakIndex >= 0) {
            Text(
                text = stringResource(
                    R.string.context_used_chart_peak,
                    formatCompactCount(contextBarTokens(window[peakIndex], selected)),
                ),
                style = axisTextStyle,
                color = axisColor,
                softWrap = false,
                maxLines = 1,
            )
        }
        Text(
            text = "#${window.size}",
            style = axisTextStyle,
            color = axisColor,
            softWrap = false,
        )
    }
}

@Composable
@Suppress("FunctionNaming")
private fun ContextUsageSliceRow(
    slice: ContextUsedSlice,
    dotColor: Color,
    fraction: Float,
    percent: Int,
    track: Color,
) {
    val spacing = LocalAragentSpacingTokens.current
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    val tnumStyle = MaterialTheme.typography.bodySmall.tnum
    val labelStyle = MaterialTheme.typography.bodySmall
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
            // Wave 2: one shared percent label — a positive slice that
            // rounds to 0 reads `<1%`, never a raw `0%`.
            Text(formatContextPercent(percent, slice.tokens), style = tnumStyle, color = muted)
        }
        Box(
            Modifier.fillMaxWidth().height(CONTEXT_USED_ROW_BAR_HEIGHT)
                .clip(MaterialTheme.shapes.extraSmall).background(track),
        ) {
            Box(Modifier.fillMaxWidth(fraction).height(CONTEXT_USED_ROW_BAR_HEIGHT).background(dotColor))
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
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        for (group in ContextUsedGroup.entries) {
            val groupSlices = slices.filter { it.category.group == group }
            if (groupSlices.isEmpty()) continue
            Column(verticalArrangement = Arrangement.spacedBy(spacing.xxs)) {
                // Wave 2: group subtotal pinned right in the header.
                Row(
                    Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(spacing.xs),
                ) {
                    Text(
                        stringResource(group.labelRes),
                        style = titleStyle,
                        color = onSurface,
                        modifier = Modifier.weight(1f),
                    )
                    Text(
                        formatCompactCount(contextGroupSubtotal(slices, group)),
                        style = tnumStyle,
                        color = muted,
                    )
                }
                for (slice in groupSlices) {
                    val dotColor = when (slice.category) {
                        ContextUsedCategory.System -> MaterialTheme.colorScheme.onSurfaceVariant
                        ContextUsedCategory.Tools -> LocalStatusColors.current.info
                        ContextUsedCategory.Conversation -> MaterialTheme.colorScheme.primary
                        ContextUsedCategory.ToolResults -> LocalStatusColors.current.warning
                        ContextUsedCategory.Summary -> MaterialTheme.colorScheme.tertiary
                    }
                    val fraction = (slice.tokens.toDouble() / maxTokens.toDouble()).toFloat().coerceIn(0f, 1f)
                    val percent = ((slice.tokens.toDouble() / totalTokens.toDouble()) * CONTEXT_USED_PERCENT_SCALE)
                        .roundToInt().coerceIn(0, CONTEXT_USED_PERCENT_MAX)
                    ContextUsageSliceRow(
                        slice = slice,
                        dotColor = dotColor,
                        fraction = fraction,
                        percent = percent,
                        track = track,
                    )
                }
            }
        }
    }
}
