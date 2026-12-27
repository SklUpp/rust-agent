package dev.aragent.core.ui

import androidx.compose.foundation.background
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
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
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import kotlin.math.abs

/** Semantic role of one block slot: input is the prompt/tool
 *  arguments, output the result body, error the failure text, meta the
 *  footer facts. Only [Output] carries a container fill; the rest render
 *  transparent (no role-tinted fills). */
enum class BlockRole { Input, Output, Error, Meta }

/** Drag distance a [ScrollableBlockBody] absorbs before the outer timeline
 *  starts scrolling (mirrors the thinking preview gate in chat-ui). */
private val BlockScrollParentThreshold = 120.dp

/** Height of the soft edge fade drawn over clipped scroll-body lines. */
private val BlockFadeHeight = 24.dp

/** All four corners of an expanded Output/Diff container round at
 *  8dp (2026-12-27 polish decision); symmetric slot padding lives
 *  in the caller's `contentPadding` (10dp horizontal / 8dp vertical). */
val BlockOutputShape: RoundedCornerShape = RoundedCornerShape(8.dp)

/** Which clipped edges of a scroll body need a soft fade: top while
 *  scrolled away from the start, bottom while content remains below.
 *  Pure so the clipping decision stays unit-testable. */
internal fun scrollFadeEdges(scrollValuePx: Int, scrollMaxPx: Int): Pair<Boolean, Boolean> =
    (scrollValuePx > 0) to (scrollValuePx < scrollMaxPx.coerceAtLeast(0))

/** Whether [role] paints the container fill (`surfaceContainerHigh`):
 *  only the Output role does (prototype `.tool-output`); Input stays
 *  transparent (prototype `.tool-input`). Pure so the role mapping
 *  stays unit-testable without a composition. */
internal fun blockRoleUsesContainerFill(role: BlockRole): Boolean =
    role == BlockRole.Output

/** Padding inside the visual viewer badge around its icon. */
internal val BlockViewerBadgePadding = 4.dp

/** Gap between the visual viewer badge and the content end. */
internal val BlockViewerBadgeGap = 6.dp

/** Visual viewer badge edge: icon plus symmetric horizontal padding. */
internal fun blockViewerBadgeSize(iconSize: Dp, padding: Dp): Dp =
    iconSize + padding * 2

/** End inset reserving the visual viewer badge and its gap so body text
 *  never sits under the overlay badge; zero when there is no viewer.
 *  The badge is centered in the touch box, so its near edge sits
 *  `(touchSize - badgeSize) / 2` in from the right edge: reserve that
 *  centering inset plus the badge plus the gap. */
internal fun blockViewerEndPadding(hasViewer: Boolean, badgeSize: Dp, gap: Dp, touchSize: Dp): Dp =
    if (hasViewer) (touchSize - badgeSize) / 2 + badgeSize + gap else 0.dp

/** Whether the full-screen viewer affordance shows for a scrollable body:
 *  only when the content actually overflows ([scrollMaxValue] > 0) or the
 *  caller knows it was truncated. Short/single-line bodies hide the button
 *  and reserve no end padding. Pure so the gate stays unit-testable. */
internal fun blockViewerShouldShow(
    hasViewerAction: Boolean,
    scrollMaxValue: Int,
    truncated: Boolean = false,
    forceShow: Boolean = false,
): Boolean = hasViewerAction && (forceShow || scrollMaxValue > 0 || truncated)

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
 *  measurement, so it is safe over any content. RTL-aware: start edge
 *  in LTR, end edge in RTL.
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
    verticalInset: Dp = 0.dp,
): Modifier = drawBehind {
    val stripeWidthPx = stripeRailWidthPx(size.width, width.toPx())
    if (stripeWidthPx <= 0f || size.height <= 0f) return@drawBehind
    val insetPx = verticalInset.toPx().coerceIn(0f, size.height / 2f)
    val railHeight = size.height - insetPx * 2f
    if (railHeight <= 0f) return@drawBehind
    val radiusPx = cornerRadius.toPx().coerceIn(0f, stripeWidthPx / 2f)
    drawRoundRect(
        color = color,
        topLeft = Offset(stripeRailXPx(size.width, stripeWidthPx, layoutDirection), insetPx),
        size = Size(width = stripeWidthPx, height = railHeight),
        cornerRadius = CornerRadius(radiusPx, radiusPx),
    )
}

/** One section of a flat block: fills the width, applies
 *  [contentPadding], and paints `surfaceContainerHigh` for
 *  [BlockRole.Output] (transparent otherwise). Output/Diff fills use
 *  the all-corners 8dp [BlockOutputShape]. */
@Composable
fun BlockSlot(
    role: BlockRole,
    modifier: Modifier = Modifier,
    contentPadding: PaddingValues = PaddingValues(
        horizontal = LocalAragentSpacingTokens.current.md,
        vertical = LocalAragentSpacingTokens.current.sm,
    ),
    containerFill: Color? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val usesFill = blockRoleUsesContainerFill(role)
    val background = containerFill ?: if (usesFill) {
        MaterialTheme.colorScheme.surfaceContainerHigh
    } else {
        Color.Transparent
    }
    val slotModifier = modifier
        .fillMaxWidth()
        .let { base ->
            if (usesFill) {
                base
                    .background(background, BlockOutputShape)
                    .clip(BlockOutputShape)
            } else {
                base.background(background)
            }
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
    forceViewer: Boolean = false,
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
    val iconSize = LocalAragentDimensTokens.current.iconSm
    val badgeSize = blockViewerBadgeSize(iconSize, BlockViewerBadgePadding)
    val scrollModifier = if (nestedScrollGate) {
        Modifier.nestedScroll(rememberThresholdScrollConnection(scrollGate))
    } else {
        Modifier
    }
    val viewerClick = onViewerClick
    val showViewer = blockViewerShouldShow(
        hasViewerAction = viewerClick != null,
        scrollMaxValue = scrollState.maxValue,
        truncated = truncated,
        forceShow = forceViewer,
    )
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
                .padding(
                    end = blockViewerEndPadding(
                        hasViewer = showViewer,
                        badgeSize = badgeSize,
                        gap = BlockViewerBadgeGap,
                        touchSize = LocalAragentDimensTokens.current.touchTarget,
                    ),
                ),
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
 *  [AragentIcons] OpenInNew glyph in a compact visual badge centered in
 *  a 48 dp transparent touch box. The caller owns the
 *  [contentDescription] so localized labels stay at the call site. */
@Composable
fun BlockViewerButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    contentDescription: String? = null,
) {
    val badgeShape = RoundedCornerShape(6.dp)
    val iconSize = LocalAragentDimensTokens.current.iconSm
    val badgeSize = blockViewerBadgeSize(iconSize, BlockViewerBadgePadding)
    IconButton(
        onClick = onClick,
        modifier = modifier.size(LocalAragentDimensTokens.current.touchTarget),
    ) {
        Box(
            modifier = Modifier
                .size(badgeSize)
                .clip(badgeShape)
                .background(MaterialTheme.colorScheme.surfaceContainerHighest, badgeShape),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = AragentIcons.AutoMirrored.Outlined.OpenInNew,
                contentDescription = contentDescription,
                modifier = Modifier.size(iconSize),
            )
        }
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
