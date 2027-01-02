@file:Suppress("FunctionNaming", "TooManyFunctions")

package dev.aragent.core.chatui

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.AnimationVector1D
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.calculateEndPadding
import androidx.compose.foundation.layout.calculateStartPadding
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material.icons.Icons
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.AragentMotion
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.LocalAragentStripeColors
import dev.aragent.core.ui.LocalToolSyntaxColors
import dev.aragent.core.ui.SyntaxHighlighter
import dev.aragent.core.ui.SyntaxPalette
import dev.aragent.core.ui.formatCompactCount
import dev.aragent.core.ui.formatContextPercent
import dev.aragent.core.ui.motionTween
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.rememberReduceMotion
import dev.aragent.core.ui.splitLines
import dev.aragent.core.ui.systemFontWeightAdjustment
import dev.aragent.core.ui.tnum
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.map

/** Height ceiling for the expanded input compartment (~180dp): long
 *  commands/args scroll inside it and hand the gesture back to the feed
 *  at the boundaries. */
internal val TOOL_INPUT_MAX_HEIGHT: Dp = 180.dp

/** Height ceiling for the expanded output compartment (~360dp). */
internal val TOOL_OUTPUT_MAX_HEIGHT: Dp = 360.dp

internal val TOOL_CONTAINER_CORNER: Dp = 8.dp

/** Scrollbar fade delay after the last scroll movement (~800ms). */
internal const val TOOL_SCROLLBAR_FADE_MS = 800L

/** Scrollbar alpha fade duration once the hold delay elapses. */
private const val TOOL_SCROLLBAR_FADE_TWEEN_MS = 300

private val TOOL_SCROLLBAR_WIDTH: Dp = 2.dp

/** Extra distance inside a scrollable tool body before the gesture
 *  hands off to the outer feed; avoids a fling accidentally leaving the
 *  block just after reaching its edge. */
private val TOOL_NESTED_SCROLL_HANDOFF = 64.dp

/** Ignore tiny scrollable remainders (rounding/one-pixel overflow) when
 *  deciding whether the bottom fade belongs to a real overflow. */
private val TOOL_SCROLL_FADE_MIN_OVERFLOW = 2.dp

/** Task current-tool sample cadence: updates are throttled to 250-300ms. */
internal const val TASK_TOOL_THROTTLE_MS = 280L

private const val TASK_PILL_FADE_MS = 150

private val TASK_PILL_CORNER_RADIUS: Dp = 6.dp

private val TOOL_SPINNER_STROKE_WIDTH: Dp = 1.5.dp

private const val TASK_ACTIVITY_PULSE_MS = 700

private const val TASK_ACTIVITY_MIN_ALPHA = 0.35f

private const val TASK_ACTIVITY_STATIC_ALPHA = 0.85f

private const val TOOL_SCROLLBAR_TRACK_ALPHA = 0.55f

/** 10dp activity indicator segment inside the live task pill. */
private val TASK_ACTIVITY_INDICATOR_SIZE: Dp = 10.dp

/** Muted alpha for the OFF wrap icon in the expanded header. */
private const val TOOL_WRAP_OFF_ALPHA = 0.55f

/** Min line length for the floating Wrap button. */
internal const val TOOL_WRAP_LONG_LINE_MIN_CHARS = 64

/** Maximum share of the header width the tool name may occupy before
 *  ellipsizing; keeps room for input and meta pills on 360dp. */
private const val TOOL_HEADER_TITLE_MAX_FRACTION = 0.45f

/** Header hit target: slightly tighter than 48dp so stacked collapsed
 *  tool cards read compactly while preserving a comfortable touch zone. */
private val TOOL_HEADER_CONTROL_SIZE: Dp = 44.dp

/** Collapsed tool rows inside an actions list use a shorter header so
 *  consecutive tools (for example bash followed by edit) do not leave a
 *  large gap between their one-line headers. */
private val TOOL_HEADER_COMPACT_SIZE: Dp = 36.dp

/** Syntax shade alphas: keyword 100%, string/number 72%, comment 48%. */
private const val SYNTAX_STRING_ALPHA = 0.72f
private const val SYNTAX_NUMBER_ALPHA = 0.72f
private const val SYNTAX_COMMENT_ALPHA = 0.48f

/** Bottom gradient fade height on clipped scrollable bodies (wave 1.2). */
internal val TOOL_SCROLL_BOTTOM_FADE_HEIGHT: Dp = 20.dp

/** Top gradient fade height, mirroring the bottom fade: scrolled
 *  content fades into the compartment edge it passes under. */
internal val TOOL_SCROLL_TOP_FADE_HEIGHT: Dp = 20.dp

/** Input bottom padding for `:outline` reads. */
private val TOOL_OUTLINE_INPUT_BOTTOM_PADDING: Dp = 6.dp

/**
 * Host hook invoked immediately BEFORE a manual tool-card expand/collapse
 * flips state. The feed host must park its FollowScrollMachine in
 * USER_INSPECTING (and block programmatic re-scroll) inside this callback
 * so the layout change never yanks the viewport. Null outside a host
 * (previews/tests); the host provides it once around the chat feed.
 */
val LocalToolInspectOnToggle = compositionLocalOf<(() -> Unit)?> { null }

/** Host hook that quotes tool content (`> ...`) into the composer; null
 *  outside a host (previews/tests). */
val LocalToolQuote = compositionLocalOf<((String) -> Unit)?> { null }

/** Result of the header layout decision: whether the dynamic FullView
 *  arrow shows. The header carries a one-line argument preview and the
 *  verdict still comes solely from the output side. */
@Immutable
internal data class ToolHeaderLayoutDecision(
    val showExpandArrow: Boolean,
)

/**
 * Pure header layout decision: the header never renders input text,
 * so the FullView arrow shows only on expanded cards with a real
 * output-side overflow (measured output overflow, truncation, or
 * multiple output tabs) and an expand action — never on collapsed
 * rows, never without the action.
 */
internal fun computeToolHeaderLayout(
    outputOverflows: Boolean,
    truncated: Boolean,
    tabCount: Int,
    hasExpandAction: Boolean,
    expanded: Boolean,
): ToolHeaderLayoutDecision =
    ToolHeaderLayoutDecision(
        showExpandArrow = expanded && hasExpandAction &&
            (outputOverflows || truncated || tabCount > 1),
    )

/** Width of one meta pill from REAL measured text width plus the pill's
 *  own padding/icon geometry (matches [ToolMetaPill]). Pure/testable. */
internal fun metaPillWidthPx(
    textWidthPx: Float,
    hasIcon: Boolean,
    horizontalPaddingPx: Float,
    iconSizePx: Float,
    iconGapPx: Float,
): Float {
    val iconPart = if (hasIcon) {
        iconSizePx + if (textWidthPx > 0f) iconGapPx else 0f
    } else {
        0f
    }
    return horizontalPaddingPx * 2f + iconPart + textWidthPx
}

/**
 * Pure bounded-scroll consume/yield decision for the nested-scroll
 * connection: a vertical gesture is consumed only when the body can
 * actually scroll (maxValue > 0) in the gesture's direction; otherwise
 * the delta yields to the outer feed LazyColumn so short blocks never
 * intercept.
 */
internal fun nestedScrollConsumeY(
    availableY: Float,
    scrollValue: Int,
    scrollMaxValue: Int,
): Float = when {
    scrollMaxValue <= 0 -> 0f
    availableY > 0f && scrollValue > 0 -> availableY
    availableY < 0f && scrollValue < scrollMaxValue -> availableY
    else -> 0f
}

/** Whether a completed output is predicted to overflow the output
 *  ceiling from its real line count and line height (collapsed header
 *  arrow; expanded bodies measure their actual scroll range). */
internal fun toolOutputOverflowsEstimate(
    lineCount: Int,
    lineHeightDp: Float,
    maxHeightDp: Float,
    truncated: Boolean,
): Boolean = when {
    truncated -> true
    lineCount <= 0 || lineHeightDp <= 0f || maxHeightDp <= 0f -> false
    else -> lineCount.toFloat() * lineHeightDp > maxHeightDp
}

/**
 * Capped variant of [toolOutputOverflowsEstimate] over verbatim lines:
 * iterates lines lazily and stops as soon as the accumulated visual line
 * count overflows the ceiling, so huge outputs cost the threshold plus
 * at most one line instead of every line. The visual line count only
 * grows (each line contributes >= 1) and the estimate is monotonic in
 * that count, so early exit yields the exact same boolean as measuring
 * every line.
 */
internal fun toolOutputOverflowsCapped(
    text: String,
    lineHeightDp: Float,
    maxHeightDp: Float,
    truncated: Boolean,
    measureVisualLines: (String) -> Int,
): Boolean {
    var overflow = truncated
    val boundsValid = lineHeightDp > 0f && maxHeightDp > 0f
    val measurable = boundsValid && text.isNotEmpty()
    if (!overflow && measurable) {
        var visualLines = 0
        var index = 0
        val length = text.length
        while (index < length && !overflow) {
            val newline = text.indexOf('\n', index)
            val end = if (newline < 0) length else newline
            visualLines += measureVisualLines(text.substring(index, end)).coerceAtLeast(1)
            overflow = visualLines.toFloat() * lineHeightDp > maxHeightDp
            if (newline < 0) break
            index = newline + 1
        }
    }
    return overflow
}

/** Wrap shows only for non-empty text outputs with a long line;
 *  never 1-line errors/empty/Glob/multi-Read ([excludedToolOutput]). */
internal fun toolOutputWrapButtonVisible(
    hasOutput: Boolean,
    hasLongLine: Boolean,
    isSingleLineError: Boolean,
    excludedToolOutput: Boolean,
): Boolean = hasOutput && hasLongLine && !isSingleLineError && !excludedToolOutput

/** Lazy scan: stops at the first long line. */
internal fun outputHasLongLine(
    text: String,
    minChars: Int = TOOL_WRAP_LONG_LINE_MIN_CHARS,
): Boolean = text.lineSequence().any { it.length > minChars }

/**
 * Runs a manual expand/collapse toggle in the mandatory order: the
 * pre-change hook fires while the old [current] value is still in effect
 * (the host parks the follow machine in USER_INSPECTING), then
 * [onStateChange] receives the flipped value. Pure ordering seam pinned
 * by unit tests.
 */
internal fun runToolExpandToggle(
    current: Boolean,
    onBeforeStateChange: () -> Unit,
    onStateChange: (Boolean) -> Unit,
): Boolean {
    val next = !current
    onBeforeStateChange()
    onStateChange(next)
    return next
}

/** Range suffix of one formatted read target (`path:10-55` -> `10-55`;
 *  null when the target carries no selector). Pure/testable. */
internal fun toolReadTargetRange(target: String): String? {
    val trimmed = target.trim()
    val colon = trimmed.lastIndexOf(':')
    if (colon <= 0) return null
    val suffix = trimmed.substring(colon + 1)
    return suffix.takeIf { it.isNotEmpty() && (it[0].isDigit() || it[0] == '-') }
}

/** Path part of one formatted read target (drops a numeric selector). */
internal fun toolReadTargetPath(target: String): String {
    val trimmed = target.trim()
    val colon = trimmed.lastIndexOf(':')
    if (colon <= 0) return trimmed
    val suffix = trimmed.substring(colon + 1)
    return if (suffix.isNotEmpty() && (suffix[0].isDigit() || suffix[0] == '-')) {
        trimmed.substring(0, colon)
    } else {
        trimmed
    }
}

/** First line number of a read range (`10-55` -> 10, default 1). */
internal fun toolReadStartLine(range: String?): Int {
    val head = range?.substringBefore('-')?.takeWhile { it.isDigit() }.orEmpty()
    return head.toIntOrNull()?.takeIf { it > 0 } ?: 1
}

/** True when [target] selects the declaration outline (`path:outline`). */
internal fun isOutlineReadTarget(target: String): Boolean {
    val trimmed = target.trim()
    val colon = trimmed.lastIndexOf(':')
    return colon > 0 && trimmed.substring(colon + 1).equals("outline", ignoreCase = true)
}

/** True for `[lines 10-55] signature` outline lines. */
internal fun readLineCarriesOwnRange(line: String): Boolean =
    line.trimStart().startsWith("[lines ")

/** True when the first non-blank line carries its own range. */
internal fun readLinesCarryOwnRanges(lines: List<String>): Boolean =
    lines.firstOrNull { it.isNotBlank() }?.let(::readLineCarriesOwnRange) == true

/** Hide the synthetic gutter for `:outline` or ranged bodies. */
internal fun readShouldHideGutter(target: String?, lines: List<String>): Boolean =
    isOutlineReadTarget(target.orEmpty()) || readLinesCarryOwnRanges(lines)

/** True while the body can still scroll forward. */
internal fun scrollCanShowBottomFade(scrollValue: Int, scrollMaxValue: Int): Boolean =
    scrollMaxValue > 0 && scrollValue < scrollMaxValue

/** True while the body has scrolled back from its top (content is
 *  passing under the top edge, mirroring [scrollCanShowBottomFade]). */
internal fun scrollCanShowTopFade(scrollValue: Int, scrollMaxValue: Int): Boolean =
    scrollMaxValue > 0 && scrollValue > 0

/** True while a full-view code body has scrolled away from its first
 *  row (content passing under the top edge). Pure; unit-tested. */
internal fun fullViewTopFadeVisible(
    firstVisibleItemIndex: Int,
    firstVisibleItemScrollOffset: Int,
): Boolean = firstVisibleItemIndex > 0 || firstVisibleItemScrollOffset > 0

/** Draw-only top fade over scrolled content (mirrors the bottom fade
 *  in [ToolScrollableContent]): when [visible] reads true in the draw
 *  phase, paints a [TOOL_SCROLL_TOP_FADE_HEIGHT] gradient from
 *  [fadeColor] to transparent over the top edge. No layout or
 *  hit-testing change. */
internal fun Modifier.scrollTopFade(
    fadeColor: Color,
    visible: () -> Boolean,
): Modifier = drawWithContent {
    drawContent()
    if (visible()) {
        val fadeHeightPx = TOOL_SCROLL_TOP_FADE_HEIGHT.toPx()
        val fadeBottom = minOf(fadeHeightPx, size.height)
        drawRect(
            brush = Brush.verticalGradient(
                colors = listOf(fadeColor, Color.Transparent),
                startY = 0f,
                endY = fadeBottom,
            ),
            topLeft = Offset(0f, 0f),
            size = Size(size.width, fadeBottom),
        )
    }
}

/** Collapsed multi-file Read preview: first path plus `+<N-1>`. Pure. */
internal fun collapsedReadHeader(paths: List<String>): String? = when {
    paths.isEmpty() -> null
    paths.size == 1 -> paths[0].takeIf { it.isNotBlank() }
    else -> "${paths[0]} +${paths.size - 1}"
}

/**
 * Tab index seam for the multi-file Read full view: the index of the
 * titled section/tab that corresponds to tapped [target], or 0 when
 * unmatched. Wave 1.3's FullViewSheet consumes the same index as its
 * initial tab.
 */
internal fun readFullViewTabIndex(
    sections: List<Pair<String?, List<String>>>,
    target: String,
): Int {
    val titled = sections.filter { it.first != null }
    if (titled.isEmpty()) return 0
    val base = toolReadTargetPath(target)
    val exact = titled.indexOfFirst { (title, _) ->
        title == target || (title != null && toolReadTargetPath(title) == base)
    }
    return exact.coerceAtLeast(0)
}

/** Current subagent tool token from the parent Task call's live progress
 *  tail: progress lines are `[<short-id>] <summary>` where the summary
 *  starts with the child tool name. Returns the first token of the last
 *  non-blank line (null when no progress yet). Pure/testable. */
internal fun taskCurrentToolFromProgress(partialOutput: String): String? {
    val line = partialOutput.lineSequence()
        .map { it.trim() }
        .lastOrNull { it.isNotEmpty() }
        ?: return null
    val withoutPrefix = if (line.startsWith("[")) {
        line.substringAfter("] ", missingDelimiterValue = line).trim()
    } else {
        line
    }
    return withoutPrefix.substringBefore(' ').trim().takeIf { it.isNotEmpty() }
}

/**
 * Unified tool container:
 * - frameless header row: tool title, one-line argument preview
 *   (`headerInputText`, truncated by the per-tool rule
 *   [headerInputPolicy]), meta pills / warning / drill / FullView
 *   arrow / chevron, long-press menu;
 * - expanded assembly below the header: one shared `outlineVariant`
 *   rounded frame around the transparent input block and the tonal
 *   output block, separated by the same 1dp hairline (chat assembly);
 * - collapsed renders the header row only.
 */
@Composable
@Suppress("LongParameterList", "LongMethod", "CyclomaticComplexMethod")
internal fun ToolContainer(
    toolKey: String,
    expanded: Boolean,
    onToggle: () -> Unit,
    title: String,
    titleItalic: Boolean = false,
    metaPills: List<MetaPillSegment> = emptyList(),
    headerInputText: String? = null,
    headerInputPolicy: ToolInputTruncation = ToolInputTruncation.Middle,
    onLongClick: (() -> Unit)? = null,
    running: Boolean = false,
    warningBadge: Int = 0,
    drillContentDescription: String? = null,
    onDrillClick: (() -> Unit)? = null,
    taskProgress: String? = null,
    taskRunning: Boolean = false,
    outputOverflows: Boolean = false,
    truncated: Boolean = false,
    outputTabCount: Int = 1,
    hasHeaderExpandAction: Boolean = false,
    onHeaderExpand: (() -> Unit)? = null,
    inputContent: (@Composable () -> Unit)? = null,
    outputContent: @Composable (Boolean) -> Unit = { _ -> },
    initialOutputWrap: Boolean = true,
    showOutputWrapButton: Boolean = false,
    compactInputBottom: Boolean = false,
    onOutputOverflowChange: (Boolean) -> Unit = {},
    modifier: Modifier = Modifier,
) {
    val spacing = LocalAragentSpacingTokens.current
    var measuredOutputOverflow by remember(toolKey) { mutableStateOf(false) }
    var outputWrap by rememberSaveable(toolKey) { mutableStateOf(initialOutputWrap) }
    val taskRawTool by rememberThrottledTaskTool(progress = taskProgress, running = taskRunning)
    val taskToolLabel = if (taskRunning) taskRawTool?.let(::toolDisplayName) else null
    val effectiveOutputOverflow = outputOverflows || (expanded && measuredOutputOverflow)
    val density = LocalDensity.current
    BoxWithConstraints(modifier = modifier.fillMaxWidth()) {
        val startPaddingPx = with(density) { spacing.sm.toPx() }
        val contentWidthPx = with(density) { maxWidth.toPx() } - startPaddingPx
        val layout = rememberToolHeaderLayout(
            totalWidthPx = contentWidthPx.coerceAtLeast(0f),
            outputOverflows = effectiveOutputOverflow,
            truncated = truncated,
            tabCount = outputTabCount,
            hasExpandAction = hasHeaderExpandAction && onHeaderExpand != null,
            expanded = expanded,
        )
        // Frameless header stands alone; expanded input+output live in
        // one shared bordered assembly below it.
        Column(
            modifier = Modifier.fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(spacing.xxs),
        ) {
            ToolHeader(
                layout = layout.decision,
                titleMaxWidth = layout.titleMaxWidth,
                title = title,
                titleItalic = titleItalic,
                expanded = expanded,
                onToggle = onToggle,
                onLongClick = onLongClick,
                metaPills = metaPills,
                headerInputText = if (expanded) null else headerInputText,
                headerInputPolicy = headerInputPolicy,
                taskCurrentTool = taskToolLabel,
                warningBadge = warningBadge,
                drillContentDescription = drillContentDescription,
                onDrillClick = onDrillClick,
                hasExpandAction = hasHeaderExpandAction && onHeaderExpand != null,
                onHeaderExpand = onHeaderExpand,
                showWrapToggle = expanded && showOutputWrapButton,
                wrap = outputWrap,
                onToggleWrap = { outputWrap = !outputWrap },
                running = running,
            )
            FoldVisibility(visible = expanded) {
                val assemblyShape = RoundedCornerShape(TOOL_CONTAINER_CORNER)
                val assemblyOutline = MaterialTheme.colorScheme.outlineVariant
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(assemblyShape)
                        .border(1.dp, assemblyOutline, assemblyShape),
                ) {
                    if (inputContent != null) {
                        ToolInputCompartment(compactBottom = compactInputBottom) {
                            inputContent()
                        }
                        HorizontalDivider(color = assemblyOutline, thickness = 1.dp)
                    }
                    ToolOutputCompartment(
                        wrap = outputWrap,
                        showWrapButton = showOutputWrapButton,
                        running = running,
                        onOverflowChange = { overflow ->
                            if (overflow != measuredOutputOverflow) {
                                measuredOutputOverflow = overflow
                                onOutputOverflowChange(overflow)
                            }
                        },
                        content = outputContent,
                    )
                }
            }
        }
    }
}

private data class ToolHeaderLayout(
    val decision: ToolHeaderLayoutDecision,
    val titleMaxWidth: Dp,
)

@Composable
@Suppress("CyclomaticComplexMethod", "LongParameterList", "LongMethod")
private fun rememberToolHeaderLayout(
    totalWidthPx: Float,
    outputOverflows: Boolean,
    truncated: Boolean,
    tabCount: Int,
    hasExpandAction: Boolean,
    expanded: Boolean,
): ToolHeaderLayout {
    val density = LocalDensity.current
    return remember(
        totalWidthPx,
        outputOverflows,
        truncated,
        tabCount,
        hasExpandAction,
        expanded,
        density,
    ) {
        // Title cap from the measured width; pill/trailing widths are
        // not folded into an input slot (header has no input), so they
        // are not measured here — pills render at natural width and
        // the title ellipsizes against the cap.
        val titleMaxWidthPx = totalWidthPx * TOOL_HEADER_TITLE_MAX_FRACTION
        val decision = computeToolHeaderLayout(
            outputOverflows = outputOverflows,
            truncated = truncated,
            tabCount = tabCount,
            hasExpandAction = hasExpandAction,
            expanded = expanded,
        )
        val titleMaxWidthDp = with(density) { titleMaxWidthPx.coerceAtLeast(0f).toDp() }
        ToolHeaderLayout(decision = decision, titleMaxWidth = titleMaxWidthDp)
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
@Suppress("CyclomaticComplexMethod", "FunctionNaming", "LongMethod", "LongParameterList")
private fun ToolHeader(
    layout: ToolHeaderLayoutDecision,
    titleMaxWidth: Dp,
    title: String,
    titleItalic: Boolean,
    expanded: Boolean,
    onToggle: () -> Unit,
    onLongClick: (() -> Unit)?,
    metaPills: List<MetaPillSegment>,
    headerInputText: String?,
    headerInputPolicy: ToolInputTruncation,
    taskCurrentTool: String?,
    warningBadge: Int,
    drillContentDescription: String?,
    onDrillClick: (() -> Unit)?,
    hasExpandAction: Boolean,
    onHeaderExpand: (() -> Unit)?,
    showWrapToggle: Boolean = false,
    wrap: Boolean = true,
    onToggleWrap: (() -> Unit)? = null,
    running: Boolean,
) {
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    val haptic = LocalHapticFeedback.current
    val reduceMotion = rememberReduceMotion()
    val headerControlSize = if (!expanded && LocalInActionsList.current) {
        TOOL_HEADER_COMPACT_SIZE
    } else {
        TOOL_HEADER_CONTROL_SIZE
    }
    val wrapTint by animateFloatAsState(
        targetValue = if (wrap) 1f else TOOL_WRAP_OFF_ALPHA,
        animationSpec = motionTween(
            reduceMotion = reduceMotion,
            durationMillis = AragentMotion.SHORT2_MS,
            easing = AragentMotion.standard,
        ),
        label = "toolWrapTint",
    )
    val toggleWithHaptic: () -> Unit = {
        haptic.performHapticFeedback(HapticFeedbackType.Confirm)
        onToggle()
    }
    val titleStyle = MaterialTheme.typography.labelMedium.copy(
        fontWeight = normalizedFontWeight(
            if (titleItalic) FontWeight.Normal else FontWeight.SemiBold,
            systemFontWeightAdjustment(),
        ),
        fontStyle = if (titleItalic) FontStyle.Italic else FontStyle.Normal,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    val expandDescription = stringResource(
        if (expanded) R.string.tool_collapse_details else R.string.tool_expand_details,
    )
    val showDrill = onDrillClick != null
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = headerControlSize)
            .clip(RoundedCornerShape(TOOL_CONTAINER_CORNER))
            .combinedClickable(
                onClick = toggleWithHaptic,
                onLongClick = onLongClick,
                role = Role.Button,
            )
            .semantics { stateDescription = expandDescription }
            .padding(start = spacing.xs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        if (running) {
            CircularProgressIndicator(
                modifier = Modifier.size(dimens.iconSm),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                strokeWidth = TOOL_SPINNER_STROKE_WIDTH,
            )
        }
        Text(
            text = title,
            style = titleStyle,
            maxLines = 1,
            softWrap = false,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.widthIn(max = titleMaxWidth),
        )
        if (!headerInputText.isNullOrBlank()) {
            ToolHeaderInputText(
                text = headerInputText,
                policy = headerInputPolicy,
                modifier = Modifier.weight(1f),
            )
        } else {
            Spacer(modifier = Modifier.weight(1f))
        }
        // Wrap toggle lives in the expanded header; hidden while collapsed
        // or when the body has no long lines.
        if (showWrapToggle && onToggleWrap != null) {
            IconButton(
                onClick = onToggleWrap,
                modifier = Modifier.size(headerControlSize),
            ) {
                Icon(
                    imageVector = AragentIcons.Outlined.WrapText,
                    contentDescription = stringResource(R.string.diff_wrap_toggle),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = wrapTint),
                    modifier = Modifier.size(dimens.iconSm),
                )
            }
        }
        // FullView sits before the trailing meta pills so showing it
        // never shifts the time pill away from the chevron.
        if (layout.showExpandArrow && hasExpandAction && onHeaderExpand != null) {
            IconButton(
                onClick = onHeaderExpand,
                modifier = Modifier.size(headerControlSize),
            ) {
                Icon(
                    imageVector = AragentIcons.AutoMirrored.Outlined.OpenInNew,
                    contentDescription = stringResource(R.string.tool_open_full_view),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(dimens.iconSm),
                )
            }
        }
        val hasTrailing = warningBadge > 0 || showDrill ||
            metaPills.isNotEmpty() || taskCurrentTool != null
        if (hasTrailing) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(spacing.xs),
            ) {
                if (warningBadge > 0) {
                    Text(
                        text = "⚠ $warningBadge",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurface,
                        softWrap = false,
                        maxLines = 1,
                    )
                }
                if (showDrill) {
                    IconButton(
                        onClick = { onDrillClick?.invoke() },
                        modifier = Modifier.size(headerControlSize),
                    ) {
                        Icon(
                            imageVector = AragentIcons.Outlined.CallSplit,
                            contentDescription = drillContentDescription,
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(dimens.iconSm),
                        )
                    }
                }
                if (metaPills.isNotEmpty() || taskCurrentTool != null) {
                    ToolMetaPillRow(
                        pills = metaPills,
                        taskCurrentTool = taskCurrentTool,
                    )
                }
            }
        }
        IconButton(
            onClick = toggleWithHaptic,
            modifier = Modifier
                .size(headerControlSize)
                .semantics { contentDescription = expandDescription },
        ) {
            ChevronGlyph(expanded = expanded)
        }
    }
}

/** One-line header argument preview truncated with the per-tool rule
 *  against the real available width (52-char cap first). */
@Composable
@Suppress("FunctionNaming")
private fun ToolHeaderInputText(
    text: String,
    policy: ToolInputTruncation,
    modifier: Modifier = Modifier,
) {
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val style = AragentMono.label
    BoxWithConstraints(modifier = modifier) {
        val maxWidthPx = with(density) { maxWidth.toPx() }
        val shown = remember(text, policy, maxWidthPx, measurer, density, style) {
            if (maxWidthPx <= 0f) {
                truncateToolInput(text, policy)
            } else {
                truncateToolInputToFit(text, policy) { candidate ->
                    measurer.measure(
                        text = AnnotatedString(candidate),
                        style = style,
                        overflow = TextOverflow.Clip,
                        softWrap = false,
                        maxLines = 1,
                        constraints = Constraints(),
                    ).size.width <= maxWidthPx
                }
            }
        }
        Text(
            text = shown,
            style = style,
            color = MaterialTheme.colorScheme.onSurface,
            maxLines = 1,
            softWrap = false,
            overflow = TextOverflow.Clip,
        )
    }
}

@Composable
internal fun ToolMetaPillRow(
    pills: List<MetaPillSegment>,
    taskCurrentTool: String? = null,
) {
    val spacing = LocalAragentSpacingTokens.current
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        pills.forEach { pill -> ToolMetaPill(spec = pill) }
        if (taskCurrentTool != null) {
            if (pills.isNotEmpty()) {
                Text(
                    text = "|",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    softWrap = false,
                    maxLines = 1,
                )
            }
            TaskActivityPill(currentTool = taskCurrentTool)
        }
    }
}

/** Chat-header metadata mirrored into the FullView header: warning
 *  badge plus the same meta pills shown on the tool card. */
@Composable
@Suppress("FunctionNaming")
internal fun FullViewHeaderMeta(
    metaPills: List<MetaPillSegment>,
    warningBadge: Int,
    taskCurrentTool: String? = null,
) {
    val spacing = LocalAragentSpacingTokens.current
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        if (warningBadge > 0) {
            Text(
                text = "⚠ $warningBadge",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurface,
                softWrap = false,
                maxLines = 1,
            )
        }
        if (metaPills.isNotEmpty() || taskCurrentTool != null) {
            ToolMetaPillRow(pills = metaPills, taskCurrentTool = taskCurrentTool)
        }
    }
}

@Composable
private fun TaskActivityPill(currentTool: String) {
    val spacing = LocalAragentSpacingTokens.current
    val shape = RoundedCornerShape(TASK_PILL_CORNER_RADIUS)
    val reduceMotion = rememberReduceMotion()
    val fadeDuration = if (reduceMotion) 0 else TASK_PILL_FADE_MS
    Row(
        modifier = Modifier
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceContainerHigh, shape)
            .padding(horizontal = spacing.dense, vertical = spacing.xxs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        TaskActivityIndicator(modifier = Modifier.size(TASK_ACTIVITY_INDICATOR_SIZE))
        AnimatedContent(
            targetState = currentTool,
            transitionSpec = {
                fadeIn(tween(fadeDuration)) togetherWith fadeOut(tween(fadeDuration))
            },
            label = "taskCurrentTool",
        ) { tool ->
            Text(
                text = tool,
                style = AragentMono.label.tnum,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                softWrap = false,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
private fun TaskActivityIndicator(modifier: Modifier = Modifier) {
    val reduceMotion = rememberReduceMotion()
    val pulse: Float = if (reduceMotion) {
        TASK_ACTIVITY_STATIC_ALPHA
    } else {
        val transition = rememberInfiniteTransition(label = "taskActivity")
        val animated by transition.animateFloat(
            initialValue = TASK_ACTIVITY_MIN_ALPHA,
            targetValue = 1f,
            animationSpec = infiniteRepeatable(
                animation = tween(durationMillis = TASK_ACTIVITY_PULSE_MS),
                repeatMode = RepeatMode.Reverse,
            ),
            label = "taskActivityPulse",
        )
        animated
    }
    val color = MaterialTheme.colorScheme.onSurfaceVariant
    Canvas(modifier = modifier) {
        drawCircle(color = color.copy(alpha = color.alpha * pulse))
    }
}

@Composable
private fun rememberThrottledTaskTool(
    progress: String?,
    running: Boolean,
): State<String?> {
    val latestProgress = rememberUpdatedState(progress)
    return produceState<String?>(
        initialValue = if (running) taskCurrentToolFromProgress(progress.orEmpty()) else null,
        running,
    ) {
        if (!running) {
            value = null
            return@produceState
        }
        value = taskCurrentToolFromProgress(latestProgress.value.orEmpty())
        while (true) {
            delay(TASK_TOOL_THROTTLE_MS)
            val next = taskCurrentToolFromProgress(latestProgress.value.orEmpty())
            if (next != value) value = next
        }
    }
}

@Composable
private fun ToolInputCompartment(
    compactBottom: Boolean = false,
    content: @Composable ColumnScope.() -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    // Transparent input above the tonal output inside the shared frame.
    Box(modifier = Modifier.fillMaxWidth()) {
        ToolScrollableContent(
            maxHeight = TOOL_INPUT_MAX_HEIGHT,
            wrap = true,
            bottomFadeColor = MaterialTheme.colorScheme.background,
            contentPadding = PaddingValues(
                start = spacing.md,
                end = spacing.md,
                top = spacing.sm,
                bottom = if (compactBottom) TOOL_OUTLINE_INPUT_BOTTOM_PADDING else spacing.sm,
            ),
            content = content,
        )
    }
}

@Composable
private fun ToolOutputCompartment(
    wrap: Boolean,
    showWrapButton: Boolean,
    running: Boolean,
    onOverflowChange: (Boolean) -> Unit,
    content: @Composable (Boolean) -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    // Without a wrap toggle the output always wraps: horizontal
    // scrolling and its scrollbar only exist when the toggle can turn
    // wrapping off (glob/multi-read/one-line errors never show a stray
    // scrollbar dot).
    val effectiveWrap = wrap || !showWrapButton
    // Tonal output body inside the shared input+output assembly frame.
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .background(MaterialTheme.colorScheme.surfaceContainerLow),
    ) {
        ToolScrollableContent(
            maxHeight = TOOL_OUTPUT_MAX_HEIGHT,
            wrap = effectiveWrap,
            autoFollow = running,
            bottomFadeColor = MaterialTheme.colorScheme.surfaceContainerLow,
            contentPadding = PaddingValues(
                start = spacing.md,
                end = spacing.md,
                // Small gap below the input divider (8dp): scrolled
                // content fades under the divider via the top fade
                // in ToolScrollableContent instead of a large inset.
                top = spacing.sm,
                bottom = spacing.sm,
            ),
            onOverflowChange = onOverflowChange,
        ) {
            content(effectiveWrap)
        }
    }
}

@Composable
@Suppress("CyclomaticComplexMethod", "LongMethod", "LongParameterList")
private fun ToolScrollableContent(
    maxHeight: Dp,
    wrap: Boolean,
    autoFollow: Boolean = false,
    modifier: Modifier = Modifier,
    bottomFadeColor: Color? = null,
    topFadeColor: Color? = null,
    contentPadding: PaddingValues = PaddingValues(0.dp),
    onOverflowChange: ((Boolean) -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val verticalState = rememberScrollState()
    val horizontalState = rememberScrollState()
    val followTail = remember { mutableStateOf(autoFollow) }
    val density = LocalDensity.current
    val handoffPx = with(density) { TOOL_NESTED_SCROLL_HANDOFF.toPx() }
    val fadeClearancePx = with(density) { TOOL_SCROLL_FADE_MIN_OVERFLOW.toPx() }.toInt()
    val connection = remember(verticalState, handoffPx) {
        ToolBoundedScrollConnection(
            scrollState = verticalState,
            handoffThresholdPx = handoffPx,
            onUserScrollAway = { followTail.value = false },
        )
    }
    val fade = rememberScrollbarFade(verticalState, horizontalState)
    val barColor = MaterialTheme.colorScheme.onSurfaceVariant
    LaunchedEffect(verticalState.maxValue, horizontalState.maxValue, wrap) {
        onOverflowChange?.invoke(
            verticalState.maxValue > 0 || (!wrap && horizontalState.maxValue > 0),
        )
    }
    LaunchedEffect(autoFollow) {
        if (autoFollow) followTail.value = true
    }
    LaunchedEffect(followTail.value, verticalState) {
        if (!followTail.value) return@LaunchedEffect
        snapshotFlow { verticalState.maxValue to verticalState.value }
            .collect { (maxValue, value) ->
                if (followTail.value && maxValue > 0 && value < maxValue) {
                    // Animated follow keeps streaming growth soft and
                    // is cancelled by the surrounding effect as soon as
                    // the user scrolls back toward history.
                    verticalState.animateScrollTo(maxValue)
                }
            }
    }
    val fadeColor = bottomFadeColor ?: MaterialTheme.colorScheme.background
    val topFade = topFadeColor ?: fadeColor
    val direction = LocalLayoutDirection.current
    val topInset = contentPadding.calculateTopPadding()
    val bottomInset = contentPadding.calculateBottomPadding()
    val horizontalPadding = PaddingValues(
        start = contentPadding.calculateStartPadding(direction),
        end = contentPadding.calculateEndPadding(direction),
    )
    // The top inset lives inside the scrolled content (not on the
    // viewport box) so scrolled rows pass under the compartment's
    // top edge and fade there; the bottom inset stays outside.
    val viewportMaxHeight = (maxHeight - bottomInset)
        .coerceAtLeast(0.dp)
    Box(modifier = modifier.fillMaxWidth()) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = bottomInset)
                .drawWithContent {
                    drawContent()
                    // Top fade while scrolled away from the top
                    // (draw-only, mirroring the bottom fade below):
                    // content darkens into the edge it passes under.
                    if (scrollCanShowTopFade(verticalState.value, verticalState.maxValue)) {
                        val fadeHeightPx = TOOL_SCROLL_TOP_FADE_HEIGHT.toPx()
                        val fadeBottom = minOf(fadeHeightPx, size.height)
                        drawRect(
                            brush = Brush.verticalGradient(
                                colors = listOf(topFade, Color.Transparent),
                                startY = 0f,
                                endY = fadeBottom,
                            ),
                            topLeft = Offset(0f, 0f),
                            size = Size(size.width, fadeBottom),
                        )
                    }
                    // Bottom fade while forward-scrollable (draw-only);
                    // independent of the scrollbar fade alpha below.
                    if (verticalState.maxValue > fadeClearancePx &&
                        scrollCanShowBottomFade(verticalState.value, verticalState.maxValue)
                    ) {
                        val fadeHeightPx = TOOL_SCROLL_BOTTOM_FADE_HEIGHT.toPx()
                        val fadeTop = (size.height - fadeHeightPx).coerceAtLeast(0f)
                        drawRect(
                            brush = Brush.verticalGradient(
                                colors = listOf(Color.Transparent, fadeColor),
                                startY = fadeTop,
                                endY = size.height,
                            ),
                            topLeft = Offset(0f, fadeTop),
                            size = Size(size.width, size.height - fadeTop),
                        )
                    }
                    val alpha = fade.value
                    if (alpha <= 0f) return@drawWithContent
                    val barPx = TOOL_SCROLLBAR_WIDTH.toPx()
                    val insetPx = 2.dp.toPx()
                    val trackColor = barColor.copy(alpha = barColor.alpha * alpha * TOOL_SCROLLBAR_TRACK_ALPHA)
                    val radius = CornerRadius(barPx / 2f, barPx / 2f)
                    val maxV = verticalState.maxValue
                    if (maxV > 0 && size.height > 0f) {
                        val viewport = size.height
                        val total = maxV + viewport
                        val thumb = (viewport * viewport / total)
                            .coerceIn(barPx * 2f, viewport)
                        val fraction = (verticalState.value.toFloat() / maxV).coerceIn(0f, 1f)
                        val top = (viewport - thumb) * fraction
                        drawRoundRect(
                            color = trackColor,
                            topLeft = Offset(size.width - barPx - insetPx, top),
                            size = Size(barPx, thumb),
                            cornerRadius = radius,
                        )
                    }
                    val maxH = horizontalState.maxValue
                    if (!wrap && maxH > 0 && size.width > 0f) {
                        val viewport = size.width
                        val total = maxH + viewport
                        val thumb = (viewport * viewport / total)
                            .coerceIn(barPx * 2f, viewport)
                        val fraction = (horizontalState.value.toFloat() / maxH).coerceIn(0f, 1f)
                        val left = (viewport - thumb) * fraction
                        drawRoundRect(
                            color = trackColor,
                            topLeft = Offset(left, size.height - barPx - insetPx),
                            size = Size(thumb, barPx),
                            cornerRadius = radius,
                        )
                    }
                },
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = viewportMaxHeight)
                    .nestedScroll(connection)
                    .verticalScroll(verticalState),
            ) {
                if (wrap) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(
                                start = horizontalPadding.calculateStartPadding(direction),
                                end = horizontalPadding.calculateEndPadding(direction),
                                top = topInset,
                            ),
                        content = content,
                    )
                } else {
                    Box(modifier = Modifier.horizontalScroll(horizontalState)) {
                        Column(
                            modifier = Modifier.padding(
                                start = horizontalPadding.calculateStartPadding(direction),
                                end = horizontalPadding.calculateEndPadding(direction),
                                top = topInset,
                            ),
                            content = content,
                        )
                    }
                }
            }
        }
    }
}

private class ToolBoundedScrollConnection(
    private val scrollState: ScrollState,
    private val handoffThresholdPx: Float = 0f,
    private val onUserScrollAway: () -> Unit = {},
) : NestedScrollConnection {
    private var edgeDirection = 0
    private var edgeDrainedPx = 0f

    private fun resetEdge() {
        edgeDirection = 0
        edgeDrainedPx = 0f
    }

    override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset {
        if (source == NestedScrollSource.UserInput &&
            available.y > 0f &&
            scrollState.maxValue > 0
        ) {
            onUserScrollAway()
        }
        return Offset.Zero
    }

    @Suppress("ReturnCount")
    override fun onPostScroll(
        consumed: Offset,
        available: Offset,
        source: NestedScrollSource,
    ): Offset {
        if (source != NestedScrollSource.UserInput && source != NestedScrollSource.Fling) {
            return Offset.Zero
        }
        if (scrollState.maxValue <= 0) {
            resetEdge()
            return Offset.Zero
        }
        val interior = nestedScrollConsumeY(
            availableY = available.y,
            scrollValue = scrollState.value,
            scrollMaxValue = scrollState.maxValue,
        )
        if (interior != 0f) {
            resetEdge()
            return Offset(0f, interior)
        }
        if (available.y == 0f) return Offset.Zero
        val direction = if (available.y > 0f) 1 else -1
        if (direction != edgeDirection) {
            edgeDirection = direction
            edgeDrainedPx = 0f
        }
        val remaining = (handoffThresholdPx - edgeDrainedPx).coerceAtLeast(0f)
        if (remaining <= 0f) return Offset.Zero
        val drained = minOf(kotlin.math.abs(available.y), remaining)
        edgeDrainedPx += drained
        return Offset(0f, drained * direction)
    }

    override suspend fun onPostFling(consumed: Velocity, available: Velocity): Velocity {
        resetEdge()
        return Velocity.Zero
    }
}

@Composable
private fun rememberScrollbarFade(
    verticalState: ScrollState,
    horizontalState: ScrollState,
): Animatable<Float, AnimationVector1D> {
    val reduceMotion = rememberReduceMotion()
    val alpha = remember { Animatable(0f) }
    LaunchedEffect(verticalState, horizontalState, reduceMotion) {
        var lastVertical = verticalState.value
        var lastHorizontal = horizontalState.value
        snapshotFlow {
            listOf(
                verticalState.value,
                verticalState.isScrollInProgress,
                horizontalState.value,
                horizontalState.isScrollInProgress,
            )
        }.map { snapshot ->
            val vertical = snapshot[0] as Int
            val verticalMoving = snapshot[1] as Boolean
            val horizontal = snapshot[2] as Int
            val horizontalMoving = snapshot[snapshot.lastIndex] as Boolean
            val active = vertical != lastVertical || horizontal != lastHorizontal ||
                verticalMoving || horizontalMoving
            lastVertical = vertical
            lastHorizontal = horizontal
            active
        }.filter { it }
            .collectLatest {
                alpha.snapTo(1f)
                delay(TOOL_SCROLLBAR_FADE_MS)
                alpha.animateTo(
                    targetValue = 0f,
                    animationSpec = tween(
                        durationMillis = if (reduceMotion) 0 else TOOL_SCROLLBAR_FADE_TWEEN_MS,
                    ),
                )
            }
    }
    return alpha
}

/** Theme-resolved monochrome foreground palette for tool-body and diff
 *  syntax highlighting (mirrors the CodeBlockCard / markdown wiring):
 *  four theme-derived shades — keyword onSurface, string onSurfaceVariant,
 *  comment a dimmed onSurfaceVariant and number an alpha-tinted onSurface;
 *  diff colours come from the stripe tokens. No background spans are ever
 *  emitted. */
@Composable
internal fun rememberSyntaxPalette(): SyntaxPalette {
    val colorScheme = MaterialTheme.colorScheme
    val stripeColors = LocalAragentStripeColors.current
    return remember(colorScheme, stripeColors) {
        SyntaxPalette(
            keyword = colorScheme.onSurface,
            string = colorScheme.onSurfaceVariant.copy(alpha = SYNTAX_STRING_ALPHA),
            comment = colorScheme.onSurfaceVariant.copy(alpha = SYNTAX_COMMENT_ALPHA),
            number = colorScheme.onSurface.copy(alpha = SYNTAX_NUMBER_ALPHA),
            diffAdded = stripeColors.diffAdded,
            diffRemoved = stripeColors.diffRemoved,
        )
    }
}

/** Whole-text async syntax highlight sliced into one [AnnotatedString] per
 *  verbatim line (aligned with `splitVerbatimLines`). Plain first frame;
 *  tokenization runs on Dispatchers.Default. The key group resets state on
 *  content change so stale output never shows. */
@Composable
internal fun rememberHighlightedLines(
    code: String,
    language: String,
    diffLines: Boolean = false,
): List<AnnotatedString> {
    val palette = rememberSyntaxPalette()
    val highlighted = key(code, language, palette, diffLines) {
        produceState<AnnotatedString>(initialValue = AnnotatedString(code)) {
            value = SyntaxHighlighter.highlight(code, language, palette, diffLines)
        }
    }.value
    return remember(highlighted) { highlighted.splitLines() }
}

/** One numbered code line with the compact dynamic gutter shared by
 *  Read/Write outputs (Edit diffs use DiffLinesView's gutter). */
@Composable
@Suppress("LongParameterList")
internal fun ToolGutterLine(
    number: String,
    text: String,
    gutterWidth: Dp,
    wrap: Boolean,
    color: Color,
    modifier: Modifier = Modifier,
    highlighted: AnnotatedString? = null,
    showGutter: Boolean = true,
) {
    val spacing = LocalAragentSpacingTokens.current
    val syntax = LocalToolSyntaxColors.current
    Row(modifier = modifier) {
        if (showGutter) {
            Text(
                text = number,
                style = AragentMono.label,
                color = syntax.gutter,
                softWrap = false,
                // Start-aligned so the digit column begins on the same
                // left inset as the input/output text (single-digit
                // lines previously looked indented past it).
                textAlign = TextAlign.Start,
                modifier = Modifier.width(gutterWidth),
            )
            Spacer(modifier = Modifier.width(spacing.dense))
        }
        Text(
            text = highlighted?.takeIf { it.isNotEmpty() }
                ?: AnnotatedString(text.ifEmpty { " " }),
            style = AragentMono.label,
            color = color,
            softWrap = wrap,
            modifier = if (wrap) Modifier.weight(1f) else Modifier,
        )
    }
}

/** Cap on charted turns: the latest 30 bars of the window. */
private const val CONTEXT_USED_CHART_MAX_TURNS = 30

/** Latest-[maxTurns] window of [bars]. */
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

/** Fractions rescaled to the selected series peak. */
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

/** Token subtotal of one breakdown group. */
internal fun contextGroupSubtotal(
    slices: List<ContextUsedSlice>,
    group: ContextUsedGroup,
): Long = slices.filter { it.category.group == group }.sumOf { it.tokens }

/** One treemap subdivision task for [contextUsedTreemapCells]. */
internal data class ContextUsedTreemapTask(
    val slices: List<ContextUsedSlice>,
    val left: Float,
    val top: Float,
    val width: Float,
    val height: Float,
)

/** Recursive squarified-by-halving layout for the context treemap:
 *  splits the slice list at the balance point and recurses into the
 *  long axis. */
internal fun layoutContextTreemap(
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
        val balance = kotlin.math.abs(prefix - (total - prefix))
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

/** Percent suffix for the context popup header; an unknown percent
 *  yields an empty suffix (never a fabricated 0 / `<1%`). */
internal fun contextPopupHeaderPercentSuffix(providerTotal: ContextProviderTotal?): String =
    providerTotal?.percent?.let { " · " + formatContextPercent(it, providerTotal.tokens) }.orEmpty()

@Composable
@Suppress("FunctionNaming")
internal fun ContextPopupHeader(
    providerTotal: ContextProviderTotal?,
    onDismissRequest: () -> Unit,
) {
    val dimens = LocalAragentDimensTokens.current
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
        if (providerTotal != null && providerTotal.tokens > 0L) {
            // Unknown percent stays unknown: never substitute 0 (which
            // would render a misleading `<1%`).
            val percentText = contextPopupHeaderPercentSuffix(providerTotal)
            Text(
                text = formatCompactCount(providerTotal.tokens) + percentText,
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
}

@Composable
@Suppress("FunctionNaming")
internal fun ContextChartTabs(
    selectedSeries: ContextChartSeries,
    onSelect: (ContextChartSeries) -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    Row(
        Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        for (series in ContextChartSeries.entries) {
            val isSelected = series == selectedSeries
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
                    .clickable { onSelect(series) }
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
}

@Composable
@Suppress("FunctionNaming")
internal fun ContextChartAxis(
    window: List<ContextAddedBar>,
    series: ContextChartSeries,
) {
    val peakIndex = contextBarPeak(window, series)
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
                    formatCompactCount(contextBarTokens(window[peakIndex], series)),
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
internal fun ContextAddedChartSection(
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
