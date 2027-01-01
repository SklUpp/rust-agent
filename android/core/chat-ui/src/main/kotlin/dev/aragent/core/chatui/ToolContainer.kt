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
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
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
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material.icons.Icons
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
import androidx.compose.ui.draw.alpha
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.LocalAragentStripeColors
import dev.aragent.core.ui.LocalToolSyntaxColors
import dev.aragent.core.ui.SyntaxHighlighter
import dev.aragent.core.ui.SyntaxPalette
import dev.aragent.core.ui.formatCompactCount
import dev.aragent.core.ui.formatContextPercent
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.rememberReduceMotion
import dev.aragent.core.ui.splitLines
import dev.aragent.core.ui.systemFontWeightAdjustment
import dev.aragent.core.ui.tnum
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.map
import kotlin.math.roundToInt

/** Height ceiling for the expanded input compartment (~120dp): long
 *  commands/args scroll inside it and hand the gesture back to the feed
 *  at the boundaries. */
internal val TOOL_INPUT_MAX_HEIGHT: Dp = 120.dp

/** Height ceiling for the expanded output compartment (~220-240dp). */
internal val TOOL_OUTPUT_MAX_HEIGHT: Dp = 232.dp

internal val TOOL_CONTAINER_CORNER: Dp = 8.dp

/** Scrollbar fade delay after the last scroll movement (~800ms). */
internal const val TOOL_SCROLLBAR_FADE_MS = 800L

/** Scrollbar alpha fade duration once the hold delay elapses. */
private const val TOOL_SCROLLBAR_FADE_TWEEN_MS = 300

private val TOOL_SCROLLBAR_WIDTH: Dp = 2.dp

/** Wrap toggle fade duration while scrolling. */
private const val TOOL_WRAP_SCROLL_FADE_MS = 200

/** Task current-tool sample cadence: updates are throttled to 250-300ms. */
internal const val TASK_TOOL_THROTTLE_MS = 280L

private const val TASK_PILL_FADE_MS = 150

private val TASK_PILL_CORNER_RADIUS: Dp = 6.dp

private val TOOL_WRAP_CORNER_RADIUS: Dp = 6.dp

private val TOOL_SPINNER_STROKE_WIDTH: Dp = 1.5.dp

private const val TASK_ACTIVITY_PULSE_MS = 700

private const val TASK_ACTIVITY_MIN_ALPHA = 0.35f

private const val TASK_ACTIVITY_STATIC_ALPHA = 0.85f

private const val TOOL_SCROLLBAR_TRACK_ALPHA = 0.55f

/** 10dp activity indicator segment inside the live task pill. */
private val TASK_ACTIVITY_INDICATOR_SIZE: Dp = 10.dp

/** Painted wrap chip inside the 48dp hit area. */
private val TOOL_WRAP_BUTTON_VISUAL_SIZE: Dp = 28.dp

private val TOOL_WRAP_ICON_SIZE: Dp = 14.dp

/** Muted alpha for the OFF wrap chip (container, border and glyph). */
private const val TOOL_WRAP_OFF_ALPHA = 0.55f

/** Collapsed one-line tool row height. */
private val TOOL_COLLAPSED_HEADER_HEIGHT: Dp = 36.dp

/** Min line length for the floating Wrap button. */
internal const val TOOL_WRAP_LONG_LINE_MIN_CHARS = 64

/** Maximum share of the header width the tool name may occupy before
 *  ellipsizing; keeps room for input and meta pills on 360dp. */
private const val TOOL_HEADER_TITLE_MAX_FRACTION = 0.45f

private const val TOOL_HEADER_GAP_COUNT_FALLBACK = 1

/** Length of the ` in ` joiner (space + word + space) in header input. */
private const val TOOL_HEADER_IN_JOINER_LEN = 4

/** Syntax shade alphas: keyword 100%, string/number 72%, comment 48%. */
private const val SYNTAX_STRING_ALPHA = 0.72f
private const val SYNTAX_NUMBER_ALPHA = 0.72f
private const val SYNTAX_COMMENT_ALPHA = 0.48f

/** Bottom gradient fade height on clipped scrollable bodies (wave 1.2). */
private val TOOL_SCROLL_BOTTOM_FADE_HEIGHT: Dp = 20.dp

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

/** Result of the one-pass header layout measurement: whether the dynamic
 *  FullView arrow shows, whether the header input overflows its real
 *  measured slot, the exact slot width, and whether an expanded input
 *  must move into the top input compartment. */
@Immutable
internal data class ToolHeaderLayoutDecision(
    val showExpandArrow: Boolean,
    val headerOverflow: Boolean,
    val inputOverflows: Boolean,
    val inputAvailablePx: Float,
    val relocateInputToCompartment: Boolean,
)

/**
 * Pure header layout decision over REAL measured widths (TextMeasurer):
 * title, spinner, trailing pills/badges/drill action, chevron, arrow and
 * the gap rhythm. The FullView arrow shows only on expanded cards
 * with real overflow (never collapsed); its width is deducted first.
 * When expanded and the input still does not fit one line, the
 * whole input relocates to the top input compartment instead of being
 * clipped in the header.
 */
@Suppress("LongParameterList")
internal fun computeToolHeaderLayout(
    totalWidthPx: Float,
    titleWidthPx: Float,
    spinnerWidthPx: Float,
    trailingWidthPx: Float,
    chevronWidthPx: Float,
    arrowWidthPx: Float,
    gapPx: Float,
    inputIntrinsicWidthPx: Float,
    hasInput: Boolean,
    outputOverflows: Boolean,
    truncated: Boolean,
    tabCount: Int,
    hasExpandAction: Boolean,
    expanded: Boolean,
): ToolHeaderLayoutDecision {
    val leftCount = 1 + if (spinnerWidthPx > 0f) 1 else 0
    val rightCount = 1 + if (trailingWidthPx > 0f) 1 else 0
    // The input slot (or its zero-width spacer) is always one child, so
    // the gap rhythm stays stable between collapsed and expanded states.
    val baseChildren = leftCount + TOOL_HEADER_GAP_COUNT_FALLBACK + rightCount
    val baseGaps = (baseChildren - 1).coerceAtLeast(0) * gapPx
    val baseFixed = titleWidthPx + spinnerWidthPx + trailingWidthPx + chevronWidthPx + baseGaps
    val availableNoArrow = (totalWidthPx - baseFixed).coerceAtLeast(0f)
    val overflowNoArrow = hasInput && inputIntrinsicWidthPx > availableNoArrow
    val explicitOverflow = outputOverflows || truncated || tabCount > 1
    val headerOverflow = overflowNoArrow || explicitOverflow
    val showArrow = expanded && hasExpandAction && headerOverflow
    val arrowExtra = if (showArrow) arrowWidthPx + gapPx else 0f
    val available = (availableNoArrow - arrowExtra).coerceAtLeast(0f)
    val inputOverflows = hasInput && inputIntrinsicWidthPx > available
    return ToolHeaderLayoutDecision(
        showExpandArrow = showArrow,
        headerOverflow = headerOverflow,
        inputOverflows = inputOverflows,
        inputAvailablePx = available,
        relocateInputToCompartment = expanded && hasInput && inputOverflows,
    )
}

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

/** Collapsed multi-read header: first path plus `+<N-1>`. */
internal fun collapsedReadHeader(paths: List<String>): String? = when {
    paths.isEmpty() -> null
    paths.size == 1 -> paths[0].takeIf { it.isNotBlank() }
    else -> "${paths[0]} +${paths.size - 1}"
}

/** True while the body can still scroll forward. */
internal fun scrollCanShowBottomFade(scrollValue: Int, scrollMaxValue: Int): Boolean =
    scrollMaxValue > 0 && scrollValue < scrollMaxValue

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
 * Unified tool container (PLAN.md Supplement 7 wave 1.2):
 * - one outlineVariant border, radius 8dp, around header + input + output;
 * - unified header (no tool icon, dim bold tool name, normal-brightness
 *   input, meta pills right, dynamic header-only FullView arrow, chevron);
 * - input compartment: no own fill, always wraps, ~120dp ceiling;
 * - output compartment: tonal fill, muted text, ~232dp ceiling, floating
 *   Wrap toggle, fading scrollbars, real nested scroll;
 * - the same 1dp border divides input and output (no black gap).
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
    headerInputLanguage: String? = null,
    headerInputIsPath: Boolean = false,
    headerInputItalicJoiner: Boolean = false,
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
    val density = LocalDensity.current
    val shape = RoundedCornerShape(TOOL_CONTAINER_CORNER)
    val outline = MaterialTheme.colorScheme.outlineVariant
    var measuredOutputOverflow by remember(toolKey) { mutableStateOf(false) }
    var outputWrap by rememberSaveable(toolKey) { mutableStateOf(initialOutputWrap) }
    val taskRawTool by rememberThrottledTaskTool(progress = taskProgress, running = taskRunning)
    val taskToolLabel = if (taskRunning) taskRawTool?.let(::toolDisplayName) else null
    val effectiveOutputOverflow = outputOverflows || (expanded && measuredOutputOverflow)
    BoxWithConstraints(modifier = modifier.fillMaxWidth()) {
        val startPaddingPx = with(density) { spacing.md.toPx() }
        val contentWidthPx = with(density) { maxWidth.toPx() } - startPaddingPx
        val layout = rememberToolHeaderLayout(
            totalWidthPx = contentWidthPx.coerceAtLeast(0f),
            title = title,
            titleItalic = titleItalic,
            running = running,
            inputText = headerInputText,
            metaPills = metaPills,
            taskCurrentTool = taskToolLabel,
            warningBadge = warningBadge,
            hasDrill = onDrillClick != null,
            outputOverflows = effectiveOutputOverflow,
            truncated = truncated,
            tabCount = outputTabCount,
            hasExpandAction = hasHeaderExpandAction && onHeaderExpand != null,
            expanded = expanded,
        )
        // Frameless when collapsed; hairline only when expanded.
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clip(shape)
                .then(if (expanded) Modifier.border(1.dp, outline, shape) else Modifier),
        ) {
            ToolHeader(
                layout = layout.decision,
                titleMaxWidth = layout.titleMaxWidth,
                title = title,
                titleItalic = titleItalic,
                expanded = expanded,
                onToggle = onToggle,
                onLongClick = onLongClick,
                inputText = headerInputText,
                inputLanguage = headerInputLanguage,
                inputIsPath = headerInputIsPath,
                inputItalicJoiner = headerInputItalicJoiner,
                metaPills = metaPills,
                taskCurrentTool = taskToolLabel,
                warningBadge = warningBadge,
                drillContentDescription = drillContentDescription,
                onDrillClick = onDrillClick,
                hasExpandAction = hasHeaderExpandAction && onHeaderExpand != null,
                onHeaderExpand = onHeaderExpand,
                running = running,
            )
            if (expanded) {
                val relocated = layout.decision.relocateInputToCompartment
                if (relocated) {
                    ToolInputCompartment(compactBottom = compactInputBottom) {
                        if (inputContent != null) {
                            inputContent()
                        } else if (headerInputText != null) {
                            val input = headerInputText
                            val language = headerInputLanguage
                            val annotated: AnnotatedString = if (language != null) {
                                rememberHighlightedInputText(input, language)
                            } else {
                                AnnotatedString(input)
                            }
                            Text(
                                text = annotated,
                                style = AragentMono.label,
                                color = MaterialTheme.colorScheme.onSurface,
                                softWrap = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                }
                HorizontalDivider(color = outline, thickness = 1.dp)
                ToolOutputCompartment(
                    wrap = outputWrap,
                    showWrapButton = showOutputWrapButton,
                    onToggleWrap = { outputWrap = !outputWrap },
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

private data class ToolHeaderLayout(
    val decision: ToolHeaderLayoutDecision,
    val titleMaxWidth: Dp,
)

@Composable
@Suppress("CyclomaticComplexMethod", "LongParameterList", "LongMethod")
private fun rememberToolHeaderLayout(
    totalWidthPx: Float,
    title: String,
    titleItalic: Boolean,
    running: Boolean,
    inputText: String?,
    metaPills: List<MetaPillSegment>,
    taskCurrentTool: String?,
    warningBadge: Int,
    hasDrill: Boolean,
    outputOverflows: Boolean,
    truncated: Boolean,
    tabCount: Int,
    hasExpandAction: Boolean,
    expanded: Boolean,
): ToolHeaderLayout {
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer()
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    val adjustment = systemFontWeightAdjustment()
    val labelMediumStyle = MaterialTheme.typography.labelMedium
    val monoLabelStyle = AragentMono.label
    return remember(
        totalWidthPx,
        title,
        titleItalic,
        running,
        inputText,
        metaPills,
        taskCurrentTool,
        warningBadge,
        hasDrill,
        outputOverflows,
        truncated,
        tabCount,
        hasExpandAction,
        expanded,
        density,
        measurer,
        spacing,
        dimens,
        adjustment,
        labelMediumStyle,
        monoLabelStyle,
    ) {
        val titleStyle = labelMediumStyle.copy(
            fontWeight = normalizedFontWeight(
                if (titleItalic) FontWeight.Normal else FontWeight.SemiBold,
                adjustment,
            ),
            fontStyle = if (titleItalic) FontStyle.Italic else FontStyle.Normal,
        )
        val pillStyle = monoLabelStyle.tnum
        val warningStyle = labelMediumStyle
        val titleMaxWidthPx = totalWidthPx * TOOL_HEADER_TITLE_MAX_FRACTION
        val gapPx = with(density) { spacing.xs.toPx() }
        val densePx = with(density) { spacing.dense.toPx() }
        val pillIconPx = with(density) { META_PILL_ICON_SIZE.toPx() }
        val activityIndicatorPx = with(density) { TASK_ACTIVITY_INDICATOR_SIZE.toPx() }
        val touchPx = with(density) { dimens.touchTarget.toPx() }
        val spinnerPx = if (running) with(density) { dimens.iconSm.toPx() } else 0f
        fun widthOf(text: String, style: TextStyle, maxWidthPx: Float? = null): Float {
            if (text.isEmpty()) return 0f
            val constraints = if (maxWidthPx != null && maxWidthPx.isFinite()) {
                Constraints(maxWidth = maxWidthPx.roundToInt().coerceAtLeast(0))
            } else {
                Constraints()
            }
            return measurer.measure(
                text = AnnotatedString(text),
                style = style,
                overflow = TextOverflow.Clip,
                softWrap = false,
                maxLines = 1,
                constraints = constraints,
            ).size.width.toFloat()
        }
        val titleWidthPx = widthOf(title, titleStyle, titleMaxWidthPx)
        val pillWidths = metaPills.map { pill ->
            val text = metaPillTruncate(pill.text, META_PILL_MAX_CHARS)
            val icon = pill.icon
            metaPillWidthPx(
                textWidthPx = widthOf(text, pillStyle),
                hasIcon = icon != null && metaPillIconVector(icon) != null,
                horizontalPaddingPx = densePx,
                iconSizePx = pillIconPx,
                iconGapPx = gapPx,
            )
        }
        var pillsRowWidth = pillWidths.sum() + gapPx * (pillWidths.size - 1).coerceAtLeast(0)
        if (taskCurrentTool != null) {
            val activityWidth = metaPillWidthPx(
                textWidthPx = widthOf(taskCurrentTool, pillStyle),
                hasIcon = true,
                horizontalPaddingPx = densePx,
                iconSizePx = activityIndicatorPx,
                iconGapPx = gapPx,
            )
            val activityGap = if (pillWidths.isNotEmpty()) gapPx else 0f
            val separatorWidthPx = if (pillWidths.isNotEmpty()) {
                widthOf("|", labelMediumStyle) + gapPx
            } else {
                0f
            }
            pillsRowWidth += activityGap + separatorWidthPx + activityWidth
        }
        val warningWidthPx = if (warningBadge > 0) widthOf("⚠ $warningBadge", warningStyle) else 0f
        val trailingParts = buildList {
            if (warningWidthPx > 0f) add(warningWidthPx)
            if (hasDrill) add(touchPx)
            if (pillsRowWidth > 0f) add(pillsRowWidth)
        }
        val trailingWidthPx = trailingParts.sum() + gapPx * (trailingParts.size - 1).coerceAtLeast(0)
        val inputWidthPx = when {
            inputText == null -> 0f
            inputText.contains('\n') -> Float.POSITIVE_INFINITY
            else -> widthOf(inputText, monoLabelStyle)
        }
        val decision = computeToolHeaderLayout(
            totalWidthPx = totalWidthPx,
            titleWidthPx = titleWidthPx,
            spinnerWidthPx = spinnerPx,
            trailingWidthPx = trailingWidthPx,
            chevronWidthPx = touchPx,
            arrowWidthPx = touchPx,
            gapPx = gapPx,
            inputIntrinsicWidthPx = inputWidthPx,
            hasInput = inputText != null,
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
    inputText: String?,
    inputLanguage: String?,
    inputIsPath: Boolean,
    inputItalicJoiner: Boolean,
    metaPills: List<MetaPillSegment>,
    taskCurrentTool: String?,
    warningBadge: Int,
    drillContentDescription: String?,
    onDrillClick: (() -> Unit)?,
    hasExpandAction: Boolean,
    onHeaderExpand: (() -> Unit)?,
    running: Boolean,
) {
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val haptic = LocalHapticFeedback.current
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
    val showHeaderInput = inputText != null &&
        !layout.relocateInputToCompartment &&
        layout.inputAvailablePx > 0f
    val showDrill = onDrillClick != null
    val displayedInput = remember(
        inputText,
        inputIsPath,
        layout.inputOverflows,
        layout.inputAvailablePx,
        measurer,
        density,
    ) {
        val raw = inputText ?: return@remember null
        if (!inputIsPath || !layout.inputOverflows) {
            raw
        } else {
            val maxPx = layout.inputAvailablePx
            segmentStartTruncateKeepingExtension(raw) { candidate ->
                measurer.measure(
                    text = AnnotatedString(candidate),
                    style = AragentMono.label,
                    overflow = TextOverflow.Clip,
                    softWrap = false,
                    maxLines = 1,
                    constraints = Constraints(),
                ).size.width <= maxPx
            }
        }
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = TOOL_COLLAPSED_HEADER_HEIGHT)
            .combinedClickable(
                onClick = toggleWithHaptic,
                onLongClick = onLongClick,
                role = Role.Button,
            )
            .semantics { stateDescription = expandDescription }
            .padding(start = spacing.md),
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
        if (showHeaderInput && displayedInput != null) {
            val annotated = rememberHeaderInputText(
                text = displayedInput,
                language = inputLanguage,
                italicInJoiner = inputItalicJoiner,
            )
            Text(
                text = annotated,
                style = AragentMono.label,
                color = MaterialTheme.colorScheme.onSurface,
                maxLines = 1,
                softWrap = false,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        } else {
            Spacer(modifier = Modifier.weight(1f))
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
                        modifier = Modifier.size(dimens.touchTarget),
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
        if (layout.showExpandArrow && hasExpandAction && onHeaderExpand != null) {
            IconButton(
                onClick = onHeaderExpand,
                modifier = Modifier.size(dimens.touchTarget),
            ) {
                Icon(
                    imageVector = AragentIcons.AutoMirrored.Outlined.OpenInNew,
                    contentDescription = stringResource(R.string.tool_open_full_view),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(dimens.iconSm),
                )
            }
        }
        IconButton(
            onClick = toggleWithHaptic,
            modifier = Modifier
                .size(TOOL_COLLAPSED_HEADER_HEIGHT)
                .semantics { contentDescription = expandDescription },
        ) {
            ChevronGlyph(expanded = expanded)
        }
    }
}

private fun headerInputAnnotated(text: String, italicInJoiner: Boolean): AnnotatedString {
    val inIndex = if (italicInJoiner) text.indexOf(" in ") else -1
    if (inIndex < 0) return AnnotatedString(text)
    return buildAnnotatedString {
        append(text.substring(0, inIndex + 1))
        withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
            append("in")
        }
        append(text.substring(inIndex + TOOL_HEADER_IN_JOINER_LEN))
    }
}

/** Header input text: highlighted asynchronously only when the card
 *  declares a syntax language; every other tool keeps the plain/italic
 *  header annotation path. */
@Composable
private fun rememberHeaderInputText(
    text: String,
    language: String?,
    italicInJoiner: Boolean,
): AnnotatedString = if (language == null) {
    remember(text, italicInJoiner) { headerInputAnnotated(text, italicInJoiner) }
} else {
    rememberHighlightedInputText(text, language)
}

/** Single-string async highlight for tool input (Bash/Eval): plain first
 *  frame, tokenization on Dispatchers.Default. */
@Composable
private fun rememberHighlightedInputText(text: String, language: String): AnnotatedString {
    val palette = rememberSyntaxPalette()
    return key(text, language, palette) {
        produceState<AnnotatedString>(initialValue = AnnotatedString(text)) {
            value = SyntaxHighlighter.highlight(text, language, palette)
        }
    }.value
}

@Composable
private fun ToolMetaPillRow(
    pills: List<MetaPillSegment>,
    taskCurrentTool: String?,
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

@Composable
private fun TaskActivityPill(currentTool: String) {
    val spacing = LocalAragentSpacingTokens.current
    val shape = RoundedCornerShape(TASK_PILL_CORNER_RADIUS)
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
                fadeIn(tween(TASK_PILL_FADE_MS)) togetherWith fadeOut(tween(TASK_PILL_FADE_MS))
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
    ToolScrollableContent(
        maxHeight = TOOL_INPUT_MAX_HEIGHT,
        wrap = true,
        contentPadding = PaddingValues(
            start = spacing.md,
            end = spacing.md,
            top = spacing.sm,
            bottom = if (compactBottom) TOOL_OUTLINE_INPUT_BOTTOM_PADDING else spacing.sm,
        ),
        content = content,
    )
}

@Composable
private fun ToolOutputCompartment(
    wrap: Boolean,
    showWrapButton: Boolean,
    onToggleWrap: () -> Unit,
    onOverflowChange: (Boolean) -> Unit,
    content: @Composable (Boolean) -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    val reduceMotion = rememberReduceMotion()
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .background(MaterialTheme.colorScheme.surfaceContainerLow),
    ) {
        ToolScrollableContent(
            maxHeight = TOOL_OUTPUT_MAX_HEIGHT,
            wrap = wrap,
            bottomFadeColor = MaterialTheme.colorScheme.surfaceContainerLow,
            // Right reserve keeps text clear of the wrap chip.
            contentPadding = PaddingValues(
                start = spacing.md,
                end = if (showWrapButton) {
                    spacing.md + TOOL_WRAP_BUTTON_VISUAL_SIZE + spacing.xs
                } else {
                    spacing.md
                },
                top = spacing.sm,
                bottom = spacing.sm,
            ),
            onOverflowChange = onOverflowChange,
            overlay = { scrolling ->
                if (!showWrapButton) return@ToolScrollableContent
                val wrapAlpha by animateFloatAsState(
                    targetValue = if (scrolling) 0f else 1f,
                    animationSpec = tween(if (reduceMotion) 0 else TOOL_WRAP_SCROLL_FADE_MS),
                    label = "toolWrapFade",
                )
                Box(
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .padding(top = spacing.xxs, end = spacing.xxs)
                        .alpha(wrapAlpha),
                ) {
                    ToolWrapButton(wrap = wrap, onToggle = onToggleWrap, enabled = wrapAlpha > 0.5f)
                }
            },
        ) {
            content(wrap)
        }
    }
}

@Composable
private fun ToolWrapButton(wrap: Boolean, onToggle: () -> Unit, enabled: Boolean = true) {
    val dimens = LocalAragentDimensTokens.current
    val shape = RoundedCornerShape(TOOL_WRAP_CORNER_RADIUS)
    // 28dp chip in the 48dp hit area; ON full fill, OFF 55% muted.
    val container = if (wrap) {
        MaterialTheme.colorScheme.surfaceContainerHighest
    } else {
        MaterialTheme.colorScheme.surfaceContainerHigh.copy(alpha = TOOL_WRAP_OFF_ALPHA)
    }
    val borderColor = if (wrap) {
        Color.Transparent
    } else {
        MaterialTheme.colorScheme.outlineVariant.copy(alpha = TOOL_WRAP_OFF_ALPHA)
    }
    val tint = if (wrap) {
        MaterialTheme.colorScheme.onSurfaceVariant
    } else {
        MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = TOOL_WRAP_OFF_ALPHA)
    }
    IconButton(
        onClick = onToggle,
        enabled = enabled,
        modifier = Modifier.size(dimens.touchTarget),
    ) {
        Box(
            modifier = Modifier
                .size(TOOL_WRAP_BUTTON_VISUAL_SIZE)
                .clip(shape)
                .background(container, shape)
                .border(1.dp, borderColor, shape),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = AragentIcons.Outlined.WrapText,
                contentDescription = stringResource(R.string.diff_wrap_toggle),
                tint = tint,
                modifier = Modifier.size(TOOL_WRAP_ICON_SIZE),
            )
        }
    }
}

@Composable
@Suppress("CyclomaticComplexMethod", "LongMethod", "LongParameterList")
private fun ToolScrollableContent(
    maxHeight: Dp,
    wrap: Boolean,
    modifier: Modifier = Modifier,
    bottomFadeColor: Color? = null,
    contentPadding: PaddingValues = PaddingValues(0.dp),
    onOverflowChange: ((Boolean) -> Unit)? = null,
    overlay: @Composable BoxScope.(Boolean) -> Unit = {},
    content: @Composable ColumnScope.() -> Unit,
) {
    val verticalState = rememberScrollState()
    val horizontalState = rememberScrollState()
    val connection = remember(verticalState) { ToolBoundedScrollConnection(verticalState) }
    val fade = rememberScrollbarFade(verticalState, horizontalState)
    val barColor = MaterialTheme.colorScheme.onSurfaceVariant
    LaunchedEffect(verticalState.maxValue, horizontalState.maxValue) {
        onOverflowChange?.invoke(verticalState.maxValue > 0 || horizontalState.maxValue > 0)
    }
    val scrolling = verticalState.isScrollInProgress || horizontalState.isScrollInProgress
    val fadeColor = bottomFadeColor ?: MaterialTheme.colorScheme.background
    Box(
        modifier = modifier
            .fillMaxWidth()
            .drawWithContent {
                drawContent()
                // Bottom fade while forward-scrollable (draw-only);
                // independent of the scrollbar fade alpha below.
                if (scrollCanShowBottomFade(verticalState.value, verticalState.maxValue)) {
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
                if (maxH > 0 && size.width > 0f) {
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
                .heightIn(max = maxHeight)
                .nestedScroll(connection)
                .verticalScroll(verticalState),
        ) {
            if (wrap) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(contentPadding),
                    content = content,
                )
            } else {
                Box(modifier = Modifier.horizontalScroll(horizontalState)) {
                    Column(
                        modifier = Modifier.padding(contentPadding),
                        content = content,
                    )
                }
            }
        }
        overlay.invoke(this, scrolling)
    }
}

private class ToolBoundedScrollConnection(
    private val scrollState: ScrollState,
) : NestedScrollConnection {
    override fun onPostScroll(
        consumed: Offset,
        available: Offset,
        source: NestedScrollSource,
    ): Offset = if (source == NestedScrollSource.UserInput) {
        Offset(
            0f,
            nestedScrollConsumeY(
                availableY = available.y,
                scrollValue = scrollState.value,
                scrollMaxValue = scrollState.maxValue,
            ),
        )
    } else {
        Offset.Zero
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
                textAlign = TextAlign.End,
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
