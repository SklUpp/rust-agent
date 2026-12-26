package dev.aragent.core.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.Measured
import androidx.compose.ui.layout.ParentDataModifier
import androidx.compose.ui.layout.SubcomposeLayout
import androidx.compose.ui.layout.Placeable
import androidx.compose.ui.layout.VerticalAlignmentLine
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import kotlin.math.abs

/** Semantic role of one slot inside a [BlockStack]: input is the prompt/tool
 *  arguments, output the result body, error the failure text, meta the
 *  footer facts. Only [Output] carries a container fill; the rest render
 *  transparent over the stack surface (no role-tinted fills). */
enum class BlockRole { Input, Output, Error, Meta }

/** Drag distance a [ScrollableBlockBody] absorbs before the outer timeline
 *  starts scrolling (mirrors the thinking preview gate in chat-ui). */
private val BlockScrollParentThreshold = 120.dp

/** Height of the soft edge fade drawn over clipped scroll-body lines. */
private val BlockFadeHeight = 24.dp

/** Which clipped edges of a scroll body need a soft fade: top while
 *  scrolled away from the start, bottom while content remains below.
 *  Pure so the clipping decision stays unit-testable. */
internal fun scrollFadeEdges(scrollValuePx: Int, scrollMaxPx: Int): Pair<Boolean, Boolean> =
    (scrollValuePx > 0) to (scrollValuePx < scrollMaxPx.coerceAtLeast(0))

private val BlockStackShape = RoundedCornerShape(14.dp)

/** Whether [role] paints the container fill (`surfaceContainerHigh`).
 *  Pure so the role mapping stays unit-testable without a composition. */
internal fun blockRoleUsesContainerFill(role: BlockRole): Boolean = role == BlockRole.Output

/** Dividers joining [childCount] stacked slots: one between each pair. */
internal fun blockDividerCount(childCount: Int): Int = (childCount - 1).coerceAtLeast(0)

/** Indices of children that occupy height; zero-height children (hidden
 *  folds mid-animation at rest) stay composed/placed but neither advance
 *  the stack nor attract dividers. */
internal fun blockVisibleChildIndices(heights: List<Int>): List<Int> =
    heights.indices.filter { heights[it] > 0 }

/** Dividers joining only the visible (non-zero-height) children. */
internal fun blockDividerCountForHeights(heights: List<Int>): Int =
    blockDividerCount(blockVisibleChildIndices(heights).size)

/** End inset reserving the viewer button's touch target so body text never
 *  sits under the overlay button; zero when there is no viewer. */
internal fun blockViewerEndPadding(hasViewer: Boolean, touchTarget: Dp): Dp =
    if (hasViewer) touchTarget else 0.dp

/** Whether the full-screen viewer affordance shows for a scrollable body:
 *  only when the content actually overflows ([scrollMaxValue] > 0) or the
 *  caller knows it was truncated. Short/single-line bodies hide the button
 *  and reserve no end padding. Pure so the gate stays unit-testable. */
internal fun blockViewerShouldShow(
    hasViewerAction: Boolean,
    scrollMaxValue: Int,
    truncated: Boolean = false,
): Boolean = hasViewerAction && (scrollMaxValue > 0 || truncated)

/** Splits [remainingPx] across weighted children proportionally (floor per
 *  child, leftover pixels handed out in order). Zero-sum or empty weights
 *  yield zero-height slots, mirroring a [Column] without remaining room. */
internal fun blockWeightedHeights(remainingPx: Int, weights: List<Float>): List<Int> {
    if (weights.isEmpty() || remainingPx <= 0) return List(weights.size) { 0 }
    val total = weights.sum()
    if (total <= 0f) return List(weights.size) { 0 }
    val heights = weights.map { (remainingPx * it / total).toInt() }.toMutableList()
    var leftover = remainingPx - heights.sum()
    for (index in heights.indices) {
        if (leftover <= 0) break
        if (weights[index] > 0f) {
            heights[index] += 1
            leftover -= 1
        }
    }
    return heights
}

/** X offset of a stacked child under [alignment] inside [containerWidthPx],
 *  resolved through [Alignment.Horizontal.align] so layout direction
 *  (Start/End flip in RTL) and custom alignments are honored exactly like
 *  a [Column]; clamped so over-wide children never place negatively. */
internal fun blockChildXPx(
    alignment: Alignment.Horizontal,
    containerWidthPx: Int,
    childWidthPx: Int,
    layoutDirection: LayoutDirection,
): Int = alignment.align(childWidthPx, containerWidthPx, layoutDirection)
    .coerceAtLeast(0)

/** Effective px width of a vertical stripe rail inside [containerWidthPx]:
 *  the requested width clamped to the container (and never negative), so a
 *  narrow container draws a fit-to-container rail instead of overflowing. */
internal fun stripeRailWidthPx(containerWidthPx: Float, stripeWidthPx: Float): Float =
    stripeWidthPx.coerceIn(0f, containerWidthPx.coerceAtLeast(0f))

/** X of the stripe's start edge inside [containerWidthPx]: flush at the
 *  start wall in LTR, flush at the end wall in RTL (the start edge in RTL
 *  is the right edge). Width is clamped via [stripeRailWidthPx] first. */
internal fun stripeRailXPx(
    containerWidthPx: Float,
    stripeWidthPx: Float,
    layoutDirection: LayoutDirection,
): Float {
    val container = containerWidthPx.coerceAtLeast(0f)
    val width = stripeRailWidthPx(container, stripeWidthPx)
    return if (layoutDirection == LayoutDirection.Rtl) container - width else 0f
}

/** Shared vertical stripe rail (§1.5 of the chat-containers unification doc):
 *  draws a rounded bar behind the content at its start edge, spanning the
 *  full height of the laid-out element — no sibling/IntrinsicSize
 *  measurement, so it is safe on SubcomposeLayout content ([BlockStack]
 *  throws on intrinsics). RTL-aware: start edge in LTR, end edge in RTL.
 *
 *  Two presets share this one drawing path:
 *  - transcript rail (default): [AragentDimens.stripeRailWidth] wide with
 *    [AragentDimens.stripeRailCornerRadius] rounding (thinking/list;
 *    callers pass colors only from `LocalAragentStripeColors`);
 *  - non-transcript pill: [LeftStripe] passes its 3dp token width with
 *    half-width (pill) or zero corner radius, preserving its legacy
 *    geometry for Row/overlay siblings.
 *
 *  Apply before `padding(start = …)` so the rail spans the padded box. */
@Composable
fun Modifier.verticalStripeRail(
    color: Color,
    width: Dp = LocalAragentDimensTokens.current.stripeRailWidth,
    cornerRadius: Dp = LocalAragentDimensTokens.current.stripeRailCornerRadius,
): Modifier = drawBehind {
    val stripeWidthPx = stripeRailWidthPx(size.width, width.toPx())
    if (stripeWidthPx <= 0f || size.height <= 0f) return@drawBehind
    val radiusPx = cornerRadius.toPx().coerceIn(0f, stripeWidthPx / 2f)
    drawRoundRect(
        color = color,
        topLeft = Offset(stripeRailXPx(size.width, stripeWidthPx, layoutDirection), 0f),
        size = Size(width = stripeWidthPx, height = size.height),
        cornerRadius = CornerRadius(radiusPx, radiusPx),
    )
}

/**
 * Connected block container: clips to a 14 dp rounded shape, draws a 1 dp
 * [borderColor] outline unless [bordered] is false, paints [containerFill]
 * (when non-null) behind the content, and stacks children in a column joined
 * by 1 dp `outlineVariant` (alpha) dividers. Slots are [BlockSlot]s; direct
 * children may use [ColumnScope.weight] and [ColumnScope.align] exactly
 * as in a [Column].
 *
 * Defaults (`bordered = true`, `containerFill = null`) preserve the
 * standalone-card rendering exactly. List-child cards (§1.5 of the chat
 * containers unification doc) pass `bordered = false` and, while expanded,
 * a neutral `surfaceContainerLow` [containerFill]; collapsed list rows
 * pass no fill (transparent). Output slots keep their own fill either way.
 */
@Composable
fun BlockStack(
    modifier: Modifier = Modifier,
    bordered: Boolean = true,
    containerFill: Color? = null,
    borderColor: Color = MaterialTheme.colorScheme.outlineVariant,
    content: @Composable ColumnScope.() -> Unit,
) {
    val dividerColor = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50)
    SubcomposeLayout(
        modifier = modifier
            .then(
                if (containerFill != null) {
                    Modifier.background(containerFill, BlockStackShape)
                } else {
                    Modifier
                },
            )
            .clip(BlockStackShape)
            .then(if (bordered) Modifier.border(1.dp, borderColor, BlockStackShape) else Modifier),
    ) { constraints ->
        val scope = BlockStackScope()
        val children = subcompose("content") { with(scope) { content() } }
        // Reserve for the worst-case divider count while measuring; the
        // actual dividers are composed below once zero-height (hidden)
        // children are known and excluded.
        val maxDividerCount = blockDividerCount(children.size)
        val dividerPx = 1.dp.roundToPx()
        val childMaxHeight = if (constraints.hasBoundedHeight) {
            (constraints.maxHeight - maxDividerCount * dividerPx).coerceAtLeast(0)
        } else {
            Constraints.Infinity
        }
        val loose = constraints.copy(minWidth = 0, minHeight = 0, maxHeight = childMaxHeight)
        val parentData = children.map { (it.parentData as? BlockParentData) }
        val weights = parentData.map { it?.weight }
        val placeables = arrayOfNulls<Placeable>(children.size)
        var unweightedHeight = 0
        var remainingForUnweighted = childMaxHeight
        children.forEachIndexed { index, measurable ->
            if (weights[index] == null || weights[index]!! <= 0f) {
                val measureConstraints = if (constraints.hasBoundedHeight) {
                    loose.copy(maxHeight = remainingForUnweighted)
                } else {
                    loose
                }
                placeables[index] = measurable.measure(measureConstraints)
                unweightedHeight += placeables[index]!!.height
                if (constraints.hasBoundedHeight) {
                    remainingForUnweighted =
                        (remainingForUnweighted - placeables[index]!!.height).coerceAtLeast(0)
                }
            }
        }
        val weightedWeights = weights.map { it ?: 0f }
        if (constraints.hasBoundedHeight && weightedWeights.any { it > 0f }) {
            val remaining = (constraints.maxHeight - unweightedHeight - maxDividerCount * dividerPx)
                .coerceAtLeast(0)
            val heights = blockWeightedHeights(remaining, weightedWeights)
            children.forEachIndexed { index, measurable ->
                if (weights[index] == null || weights[index]!! <= 0f) return@forEachIndexed
                val heightConstraints = if (parentData[index]?.fill == true) {
                    loose.copy(minHeight = heights[index], maxHeight = heights[index])
                } else {
                    loose.copy(minHeight = 0, maxHeight = heights[index])
                }
                placeables[index] = measurable.measure(heightConstraints)
            }
        } else {
            children.forEachIndexed { index, measurable ->
                if (placeables[index] == null) {
                    placeables[index] = measurable.measure(loose)
                }
            }
        }
        val measuredHeights = placeables.map { it?.height ?: 0 }
        val visibleIndices = blockVisibleChildIndices(measuredHeights)
        val visibleSet = visibleIndices.toSet()
        val contentWidth = visibleIndices.maxOfOrNull { placeables[it]!!.width } ?: 0
        val width = contentWidth.coerceIn(constraints.minWidth, constraints.maxWidth)
        val dividerCount = blockDividerCountForHeights(measuredHeights)
        val dividerPlaceables = (0 until dividerCount).map { index ->
            subcompose("divider-$index") {
                HorizontalDivider(color = dividerColor, thickness = 1.dp)
            }.single().measure(
                Constraints(minWidth = 0, maxWidth = width, minHeight = 0, maxHeight = dividerPx),
            )
        }
        val contentHeight = visibleIndices.sumOf { measuredHeights[it] } +
            dividerPlaceables.sumOf { it.height }
        val height = contentHeight.coerceIn(constraints.minHeight, constraints.maxHeight)
        layout(width, height) {
            var y = 0
            var dividerIndex = 0
            placeables.forEachIndexed { index, placeable ->
                val x = blockChildXPx(
                    parentData[index]?.alignment ?: Alignment.Start,
                    width,
                    placeable!!.width,
                    layoutDirection,
                )
                // Zero-height children stay placed (fold animations keep
                // their node) but neither advance y nor take a divider.
                placeable.place(x, y)
                if (index in visibleSet) {
                    y += placeable.height
                    if (dividerIndex < dividerPlaceables.size) {
                        val divider = dividerPlaceables[dividerIndex]
                        divider.placeRelative(0, y)
                        y += divider.height
                        dividerIndex += 1
                    }
                }
            }
        }
    }
}

/** One connected section of a [BlockStack]: fills the width, applies
 *  [contentPadding], and paints `surfaceContainerHigh` for [BlockRole.Output]
 *  (transparent for every other role). */
@Composable
fun BlockSlot(
    role: BlockRole,
    modifier: Modifier = Modifier,
    contentPadding: PaddingValues = PaddingValues(
        horizontal = LocalAragentSpacingTokens.current.md,
        vertical = LocalAragentSpacingTokens.current.sm,
    ),
    containerFill: Color? = null,
    leadingRailColor: Color? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val background = containerFill ?: if (blockRoleUsesContainerFill(role)) {
        MaterialTheme.colorScheme.surfaceContainerHigh
    } else {
        Color.Transparent
    }
    var slotModifier = modifier
        .fillMaxWidth()
        .background(background)
    if (leadingRailColor != null) {
        // 3dp straight staged rail spans the whole slot height, outside
        // content padding; square ends (cornerRadius 0), never a pill.
        slotModifier = slotModifier.verticalStripeRail(
            color = leadingRailColor,
            width = 3.dp,
            cornerRadius = 0.dp,
        )
    }
    Column(
        modifier = slotModifier.padding(contentPadding),
        content = content,
    )
}

/**
 * Expanded body of a block: bounded to [maxHeight] with vertical scrolling
 * (short content keeps its natural height — the cap is a maximum, never a
 * forced height) and a nested-scroll threshold gate so a drag first scrolls
 * the body and only yields to the outer timeline after ~120 dp.
 *
 * When [expanded] is false nothing is emitted (callers normally gate with
 * their own fold visibility; staying safe when the flag reaches here).
 * When [onViewerClick] is non-null the [BlockViewerButton] renders as a
 * top-end overlay only when the content actually overflows (see
 * [blockViewerShouldShow]); the content then gains end padding equal to
 * the touch target so text does not sit under it. A non-consuming final-pass
 * tap observer opens the same viewer when the overflowing body is tapped
 * (child-consumed taps and drag/selection gestures still win). Overflowing
 * edges get a soft fade in [fadeColor] (see
 * [scrollFadeEdges]) so lines clipped at the cap boundary do not cut
 * mid-glyph; the fade overlay draws only and never consumes touches.
 */
@Composable
fun ScrollableBlockBody(
    modifier: Modifier = Modifier,
    expanded: Boolean = true,
    maxHeight: Dp = LocalBlockMaxHeight.current,
    initialScrollToBottom: Boolean = false,
    followTail: Boolean = false,
    nestedScrollGate: Boolean = true,
    truncated: Boolean = false,
    viewerContentDescription: String? = null,
    onViewerClick: (() -> Unit)? = null,
    fadeColor: Color = MaterialTheme.colorScheme.surfaceContainerHigh,
    content: @Composable ColumnScope.() -> Unit,
) {
    if (!expanded) return
    val scrollState = rememberScrollState()
    val density = LocalDensity.current
    val scrollGate = remember(density) {
        ThresholdScrollGate(with(density) { BlockScrollParentThreshold.toPx() })
    }
    var initialPositionApplied by remember { mutableStateOf(false) }
    LaunchedEffect(scrollState.maxValue, followTail, initialScrollToBottom) {
        val shouldFollow = followTail || (initialScrollToBottom && !initialPositionApplied)
        if (shouldFollow) {
            scrollState.scrollTo(scrollState.maxValue)
            // Only consume the initial positioning once content actually
            // overflows; a not-yet-measured or short body retries on growth.
            if (scrollState.maxValue > 0) initialPositionApplied = true
        }
    }
    val touchTarget = LocalAragentDimensTokens.current.touchTarget
    val scrollModifier = if (nestedScrollGate) {
        Modifier.nestedScroll(rememberThresholdScrollConnection(scrollGate))
    } else {
        Modifier
    }
    val viewerClick = onViewerClick
    val showViewer = blockViewerShouldShow(viewerClick != null, scrollState.maxValue, truncated)
    Box(modifier = modifier) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = maxHeight)
                .then(scrollModifier)
                .verticalScroll(scrollState)
                .then(
                    if (showViewer && viewerClick != null) {
                        Modifier.pointerInput(viewerClick) {
                            awaitEachGesture {
                                awaitFirstDown(
                                    requireUnconsumed = false,
                                    pass = PointerEventPass.Final,
                                )
                                val up = waitForUpOrCancellation(pass = PointerEventPass.Final)
                                if (up != null && !up.isConsumed) viewerClick()
                            }
                        }
                    } else {
                        Modifier
                    },
                )
                .padding(end = blockViewerEndPadding(showViewer, touchTarget)),
            content = content,
        )
        if (scrollState.maxValue > 0) {
            // Draw-only overlay: softens lines clipped mid-glyph at the
            // cap boundary without consuming touches, so selection and
            // scrolling gestures on the content stay uncontested.
            Box(
                modifier = Modifier
                    .matchParentSize()
                    .drawBehind {
                        val (fadeTop, fadeBottom) =
                            scrollFadeEdges(scrollState.value, scrollState.maxValue)
                        val fadePx = BlockFadeHeight.toPx()
                        if (fadeTop) {
                            drawRect(
                                brush = Brush.verticalGradient(
                                    colors = listOf(fadeColor, Color.Transparent),
                                    startY = 0f,
                                    endY = fadePx,
                                ),
                                size = Size(size.width, fadePx),
                            )
                        }
                        if (fadeBottom) {
                            drawRect(
                                brush = Brush.verticalGradient(
                                    colors = listOf(Color.Transparent, fadeColor),
                                    startY = size.height - fadePx,
                                    endY = size.height,
                                ),
                                topLeft = Offset(0f, size.height - fadePx),
                                size = Size(size.width, fadePx),
                            )
                        }
                    },
            )
        }
        if (showViewer && viewerClick != null) {
            BlockViewerButton(
                onClick = viewerClick,
                modifier = Modifier.align(Alignment.TopEnd),
                contentDescription = viewerContentDescription,
            )
        }
    }
}

/** Full-screen viewer affordance for a block body: the existing
 *  [AragentIcons] OpenInNew glyph on a 48 dp touch target. The caller owns
 *  the [contentDescription] so localized labels stay at the call site. */
@Composable
fun BlockViewerButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    contentDescription: String? = null,
) {
    IconButton(
        onClick = onClick,
        modifier = modifier.size(LocalAragentDimensTokens.current.touchTarget),
    ) {
        Icon(
            imageVector = AragentIcons.AutoMirrored.Outlined.OpenInNew,
            contentDescription = contentDescription,
        )
    }
}

/** Pure threshold gate for nested scrolling inside a capped body: the drag
 *  distance actually scrolled inside accumulates (signed px) and the
 *  leftover delta is absorbed while the accumulated distance stays below
 *  the threshold; beyond it the leftover passes to the outer timeline. A
 *  direction change restarts accumulation, and [reset] (wired to both
 *  fling boundaries) zeroes it. Fling-driven (`SideEffect`) deltas never
 *  feed the gate. Adapted from chat-ui's thinking-preview gate. */
internal class ThresholdScrollGate(private val thresholdPx: Float) {
    var accumulatedPx: Float = 0f
        private set

    fun onPostScrollY(consumedY: Float, availableY: Float): Float {
        val delta = consumedY + availableY
        accumulatedPx = when {
            delta == 0f -> accumulatedPx
            accumulatedPx == 0f || (delta > 0f) == (accumulatedPx > 0f) -> accumulatedPx + delta
            else -> delta
        }
        return if (abs(accumulatedPx) < thresholdPx) availableY else 0f
    }

    fun reset() {
        accumulatedPx = 0f
    }
}

internal fun thresholdScrollConnectionFor(gate: ThresholdScrollGate) =
    object : NestedScrollConnection {
        override fun onPostScroll(
            consumed: Offset,
            available: Offset,
            source: NestedScrollSource,
        ): Offset = if (source == NestedScrollSource.UserInput) {
            Offset(0f, gate.onPostScrollY(consumed.y, available.y))
        } else {
            Offset.Zero
        }

        override suspend fun onPreFling(available: Velocity): Velocity {
            gate.reset()
            return Velocity.Zero
        }

        override suspend fun onPostFling(consumed: Velocity, available: Velocity): Velocity {
            gate.reset()
            return Velocity.Zero
        }
    }

@Composable
internal fun rememberThresholdScrollConnection(gate: ThresholdScrollGate) =
    remember(gate) { thresholdScrollConnectionFor(gate) }

private data class BlockParentData(
    val weight: Float? = null,
    val fill: Boolean = true,
    val alignment: Alignment.Horizontal? = null,
)

private class BlockParentDataModifier(
    private val data: BlockParentData,
) : ParentDataModifier {
    override fun Density.modifyParentData(parentData: Any?): Any? {
        val existing = parentData as? BlockParentData ?: return data
        return existing.copy(
            weight = data.weight ?: existing.weight,
            fill = if (data.weight != null) data.fill else existing.fill,
            alignment = data.alignment ?: existing.alignment,
        )
    }
}

/** [ColumnScope] for [BlockStack]: `weight` and `align` are carried as
 *  parent data so the subcompose measure pass can distribute leftover
 *  height and place children horizontally exactly like a [Column]. */
private class BlockStackScope : ColumnScope {
    override fun Modifier.weight(weight: Float, fill: Boolean): Modifier =
        then(BlockParentDataModifier(BlockParentData(weight = weight, fill = fill)))

    override fun Modifier.align(alignment: Alignment.Horizontal): Modifier =
        then(BlockParentDataModifier(BlockParentData(alignment = alignment)))

    // BlockStack distributes height and horizontal alignment only; alignment
    // lines are not part of its layout contract, so these are no-ops.
    override fun Modifier.alignBy(alignmentLine: VerticalAlignmentLine): Modifier = this

    override fun Modifier.alignBy(alignmentLineBlock: (Measured) -> Int): Modifier = this
}
