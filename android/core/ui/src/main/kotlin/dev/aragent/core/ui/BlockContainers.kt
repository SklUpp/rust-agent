package dev.aragent.core.ui

import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.lerp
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
import androidx.compose.ui.unit.isSpecified
import kotlinx.coroutines.flow.collect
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

/** Padding inside the visual viewer badge around its icon (14dp icon in a
 *  26dp visual badge). */
internal val BlockViewerBadgePadding = 6.dp

/** Visual viewer badge edge: icon plus symmetric horizontal padding. */
internal fun blockViewerBadgeSize(iconSize: Dp, padding: Dp): Dp =
    iconSize + padding * 2

/** Preview line cap for completed long tool outputs (§5). */
internal const val BLOCK_PREVIEW_LINE_COUNT = 12

/** Line-height estimate factor for the preview height fallback (§5). */
internal const val BLOCK_PREVIEW_LINE_HEIGHT_FACTOR = 1.35f

/** Fallback preview height when the ambient text style declares no usable
 *  line height / font size (§5: compact 10–12 line preview). */
internal val BlockPreviewFallbackHeight: Dp = 180.dp

/** Compact preview height from the ambient text style: 12 lines of
 *  [lineHeightSp] (font-scale adjusted), else 12 lines of
 *  `fontSizeSp * 1.35`, else [BlockPreviewFallbackHeight]. Pure/testable. */
internal fun blockPreviewHeightDp(lineHeightSp: Float, fontSizeSp: Float, fontScale: Float): Dp {
    val line = lineHeightSp * fontScale * BLOCK_PREVIEW_LINE_COUNT
    val font = fontSizeSp * fontScale * BLOCK_PREVIEW_LINE_HEIGHT_FACTOR * BLOCK_PREVIEW_LINE_COUNT
    return when {
        line > 0f -> line.dp
        font > 0f -> font.dp
        else -> BlockPreviewFallbackHeight
    }
}

/** Whether the full-screen viewer affordance shows for a scrollable body:
 *  only when the content actually overflows ([scrollMaxValue] > 0) or the
 *  caller knows it was truncated. Short/single-line bodies hide the button.
 *  Pure so the gate stays unit-testable. */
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

/** Animated pulse state for a transcript stripe: [alpha] pulses 0.45↔1.0
 *  while active (1200ms reverse), held at 1 otherwise; [idleBlend] fades
 *  active→idle color over 180ms on deactivation. Reduce Motion keeps both
 *  static (no infinite transition, zero-duration fade). */
class StripePulse internal constructor(
    val alpha: State<Float>,
    val idleBlend: State<Float>,
)

@Composable
fun rememberStripePulse(active: Boolean): StripePulse {
    val reduceMotion = rememberReduceMotion()
    val alpha: State<Float> = if (active && !reduceMotion) {
        val transition = rememberInfiniteTransition(label = "stripe-pulse")
        transition.animateFloat(
            initialValue = 0.45f,
            targetValue = 1f,
            animationSpec = infiniteRepeatable(
                animation = tween(durationMillis = 1200),
                repeatMode = RepeatMode.Reverse,
            ),
            label = "stripe-pulse-alpha",
        )
    } else {
        remember { mutableFloatStateOf(1f) }
    }
    val idleBlend = animateFloatAsState(
        targetValue = if (active) 1f else 0f,
        animationSpec = tween(durationMillis = if (reduceMotion) 0 else 180),
        label = "stripe-idle-fade",
    )
    return StripePulse(alpha = alpha, idleBlend = idleBlend)
}

/** Stripe rail variant whose draw phase pulses alpha while [active]
 *  (0.45↔1.0, 1200ms reverse) and fades [activeColor]→[idleColor] over
 *  180ms when active ends; geometry matches [verticalStripeRail]. Both
 *  animated states are read only inside the draw lambda, so the rail
 *  invalidates drawing without recomposing content. */
@Composable
fun Modifier.pulsingVerticalStripeRail(
    activeColor: Color,
    idleColor: Color,
    active: Boolean,
    width: Dp = LocalAragentDimensTokens.current.stripeRailWidth,
    cornerRadius: Dp = LocalAragentDimensTokens.current.stripeRailCornerRadius,
    verticalInset: Dp = 0.dp,
): Modifier {
    val pulse = rememberStripePulse(active)
    return drawBehind {
        val stripeWidthPx = stripeRailWidthPx(size.width, width.toPx())
        if (stripeWidthPx <= 0f || size.height <= 0f) return@drawBehind
        val insetPx = verticalInset.toPx().coerceIn(0f, size.height / 2f)
        val railHeight = size.height - insetPx * 2f
        if (railHeight <= 0f) return@drawBehind
        val radiusPx = cornerRadius.toPx().coerceIn(0f, stripeWidthPx / 2f)
        val blended = lerp(idleColor, activeColor, pulse.idleBlend.value)
        drawRoundRect(
            color = blended.copy(alpha = blended.alpha * pulse.alpha.value),
            topLeft = Offset(stripeRailXPx(size.width, stripeWidthPx, layoutDirection), insetPx),
            size = Size(width = stripeWidthPx, height = railHeight),
            cornerRadius = CornerRadius(radiusPx, radiusPx),
        )
    }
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
 *  When [onViewerClick] is non-null the [BlockViewerButton] renders as a
 *  pure top-end overlay only when the content actually overflows (see
 *  [blockViewerShouldShow]); the body content keeps its full width (no
 *  end padding reserved). A non-consuming final-pass tap observer opens
 *  the same viewer when the overflowing body is tapped (child-consumed
 *  taps and drag/selection gestures still win). Overflowing edges get a
 *  soft fade in [fadeColor] (see [scrollFadeEdges]) so lines clipped at
 *  the cap boundary do not cut mid-glyph; the fade overlay draws only and
 *  never consumes touches.
 *
 *  [softFollow] keeps the inner scroll pinned to the bottom while content
 *  grows (user scrolls up disable it; scrolling back to the end re-enables
 *  it). [previewOnly] shows a compact 12-line clipped preview with a
 *  bottom draw-fade and an optional tap-to-open action instead of scrolling.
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
    softFollow: Boolean = false,
    previewOnly: Boolean = false,
    onPreviewClick: (() -> Unit)? = null,
    stateKey: Any? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    if (!expanded) return
    val density = LocalDensity.current
    val viewerClick = onViewerClick
    if (previewOnly) {
        val textStyle = LocalTextStyle.current
        val previewHeight = remember(textStyle.lineHeight, textStyle.fontSize, density) {
            val lineHeight = textStyle.lineHeight.takeIf { it.isSpecified }?.value ?: 0f
            val fontSize = textStyle.fontSize.takeIf { it.isSpecified }?.value ?: 0f
            blockPreviewHeightDp(
                lineHeightSp = lineHeight,
                fontSizeSp = fontSize,
                fontScale = density.fontScale,
            )
        }
        val showViewer = blockViewerShouldShow(
            hasViewerAction = viewerClick != null,
            scrollMaxValue = 0,
            truncated = truncated || previewOnly,
            forceShow = forceViewer,
        )
        Box(modifier = modifier) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = previewHeight)
                    .clipToBounds()
                    .drawWithContent {
                        drawContent()
                        val fadePx = BlockFadeHeight.toPx().coerceAtMost(size.height)
                        if (fadePx > 0f && size.height > 0f) {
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
                    }
                    .clickable(
                        interactionSource = remember { MutableInteractionSource() },
                        indication = null,
                        enabled = onPreviewClick != null,
                    ) { onPreviewClick?.invoke() },
            ) {
                Column(modifier = Modifier.fillMaxWidth(), content = content)
            }
            if (showViewer && viewerClick != null) {
                BlockViewerButton(
                    onClick = viewerClick,
                    modifier = Modifier.align(Alignment.TopEnd),
                    contentDescription = viewerContentDescription,
                )
            }
        }
        return
    }
    val scrollState = remember(stateKey) { ScrollState(0) }
    val scrollGate = remember(density) {
        ThresholdScrollGate(with(density) { BlockScrollParentThreshold.toPx() })
    }
    var initialPositionApplied by remember(stateKey) { mutableStateOf(false) }
    val softFollowEnabled = remember(stateKey) { mutableStateOf(true) }
    LaunchedEffect(scrollState.maxValue, followTail, initialScrollToBottom) {
        val shouldFollow = followTail || (initialScrollToBottom && !initialPositionApplied)
        if (shouldFollow) {
            scrollState.scrollTo(scrollState.maxValue)
            // Only consume the initial positioning once content actually
            // overflows; a not-yet-measured or short body retries on growth.
            if (scrollState.maxValue > 0) initialPositionApplied = true
        }
    }
    LaunchedEffect(scrollState, softFollow, stateKey) {
        if (!softFollow) return@LaunchedEffect
        softFollowEnabled.value = true
        var lastValue = scrollState.value
        var lastMax = -1
        snapshotFlow {
            Triple(scrollState.value, scrollState.maxValue, scrollState.isScrollInProgress)
        }.collect { (value, max, scrolling) ->
            if (scrolling && value < lastValue) {
                softFollowEnabled.value = false
            } else if (max > 0 && value >= max) {
                softFollowEnabled.value = true
            }
            if (max > lastMax && max > 0 && softFollowEnabled.value) {
                scrollState.scrollTo(max)
                lastValue = max
            } else {
                lastValue = value
            }
            lastMax = max
        }
    }
    val scrollModifier = if (nestedScrollGate) {
        Modifier.nestedScroll(rememberThresholdScrollConnection(scrollGate))
    } else {
        Modifier
    }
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
