package dev.aragent.agent

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/**
 * Scroll policy for the reverse-layout chat feed, extracted from
 * composition so the stick/follow/jump decisions are pure, testable
 * functions. The screen only collects layout snapshots, feeds them
 * through these functions, and performs the resulting scroll calls.
 */

/** One layout snapshot for jump-pill decisions (reverse layout):
 *  whether the newest item (index 0, visual bottom) is at all visible
 *  / fully visible, its distance past the viewport end, and the
 *  viewport height — all from `layoutInfo` in one pass. Field names
 *  keep "last item" = newest-row semantics post-inversion. */
internal data class JumpSnapshot(
    val isLastItemVisible: Boolean,
    val isLastItemFullyVisible: Boolean,
    val distanceFromBottomPx: Int,
    val viewportHeightPx: Int,
    val isScrollInProgress: Boolean = false,
    /** Captured inside the snapshotFlow (snapshot state): newest end
     *  at emission time. Reading listState.canScrollBackward live at
     *  collect time raced the layout pass (audit Req3 cause 3). */
    val atContentEnd: Boolean = false,
    /** Programmatic-scroll flag captured inside the snapshot: the
     *  collector must not read it live after jump/send finally-blocks
     *  already reset it (conflated emission race). */
    val isProgrammaticScroll: Boolean = false,
    /** Index of the visually lowest laid-out visible item (-1 when
     *  none); in reverse layout that is the minimum visible index.
     *  The jump pill derives unseen-below from this snapshot state
     *  instead of reading layoutInfo during composition: unseen rows
     *  are indices below it. */
    val bottomVisibleIndex: Int = -1,
    /** User-drag flag captured inside the snapshot: drives the
     *  follow machine (drag clears follow) without reading live
     *  interaction state at collect time. */
    val isDragged: Boolean = false,
)

/**
 * Reference-counted programmatic-scroll guard for the stick machine:
 * follow/jump/send scrolls arm it so their own emissions never read
 * as user intent. Reference counting (not a plain boolean) because
 * the send animation overlaps the collector's follow scroll, and a
 * boolean would be cleared by whichever finisher runs first while
 * the other scroll is still in flight (RevScrollVmA pass-2 blocker).
 * [count] is snapshot state so `snapshotFlow` collectors tracking
 * [isProgrammatic] see arming/disarming as emissions.
 */
internal class ProgrammaticScrollGuard {
    var count by mutableStateOf(0)
        private set

    val isProgrammatic: Boolean get() = count > 0

    fun begin() {
        count++
    }

    fun end() {
        count--
    }

    suspend fun withProgrammaticScroll(block: suspend () -> Unit) {
        begin()
        try {
            block()
        } finally {
            end()
        }
    }
}

/**
 * Jump-to-latest pill visibility with hysteresis. Root cause of pill
 * jitter at the list end: the old predicate keyed on "last item any part
 * visible", which flaps frame-to-frame while a fast fling crosses the
 * viewport edge (visible -> hidden -> visible). Fix: key on the last
 * item being *fully* visible, hold the previous state while a scroll is
 * in progress, and use a lower hide threshold once shown (quarter
 * viewport) than the show threshold (full viewport).
 */
internal fun shouldShowJumpToLatest(
    isLastItemFullyVisible: Boolean,
    isLastItemVisible: Boolean,
    distanceFromBottomPx: Int,
    viewportHeightPx: Int,
    totalItemsCount: Int,
    isScrollInProgress: Boolean = false,
    previouslyShown: Boolean = false,
): Boolean {
    if (viewportHeightPx <= 0 || totalItemsCount <= 0) return false
    if (isScrollInProgress) return previouslyShown
    if (isLastItemFullyVisible) return false
    val distance = distanceFromBottomPx.coerceAtLeast(0)
    val showThresholdPx = if (previouslyShown) viewportHeightPx / 4 else viewportHeightPx
    return !isLastItemVisible || distance > showThresholdPx
}

/**
 * Stick-to-bottom pinned machine, evaluated on every scroll snapshot.
 * Rules (audit Req3, second pass):
 * - empty -> false.
 * - Viewport growth ([viewportGrew]: streaming dock hides on unpin,
 *   floating bars leave) preserves [prev] BEFORE proximity checks —
 *   layout alone must never re-pin (or unpin), including mid-drag
 *   emissions where proximity would otherwise win.
 * - Otherwise at content end -> true; distance <= enter -> true.
 * - Explicit user scroll (not programmatic) beyond ENTER clears the
 *   pin immediately — a drag ending in the dead zone must rest where
 *   the user left it (no snap-back yank on the next emission).
 * - Otherwise (idle snapshot): keep [prev] — in-place growth of the
 *   last row (streaming output, appended rows) must never unpin.
 *   Only an explicit user scroll unpins; proximity/at-end pins.
 * [isLastItemVisible], [stickExitPx], [contentGrew] and
 * [viewportShrank] are retained compatibility parameters
 * (pre-idle-semantics callers/tests); the idle path no longer
 * reads them (their old guard returned [prev], as idle does).
 */
internal fun nextStickToBottom(
    prev: Boolean,
    distancePx: Int,
    atContentEnd: Boolean,
    hasItems: Boolean,
    isLastItemVisible: Boolean = true,
    isScrollInProgress: Boolean = false,
    stickEnterPx: Int,
    stickExitPx: Int,
    programmaticScroll: Boolean = false,
    contentGrew: Boolean = false,
    viewportShrank: Boolean = false,
    viewportGrew: Boolean = false,
): Boolean {
    if (!hasItems) return false
    val userScrolling = isScrollInProgress && !programmaticScroll
    // Viewport growth (streaming dock hides when the user unpins)
    // drops distance/atContentEnd by layout alone — preserving prev
    // prevents a dock-induced re-pin yank back to the bottom. The
    // guard must precede proximity checks AND apply during active
    // drags: the growth emission typically arrives mid-drag, where
    // atContentEnd/distance<=enter would otherwise re-pin first.
    if (viewportGrew) return prev
    if (atContentEnd) return true
    if (distancePx <= stickEnterPx) return true
    if (userScrolling) return false
    // in place (streaming tool output, merged thinking) pushes
    // distance past exit without any user intent; only an active
    // user scroll unpins (above).
    return prev
}

/**
 * Follow machine (minimal, reverse layout): true while pinned to the
 * newest end. A user drag clears follow; settling at the newest end
 * restores it. While following, the collector snaps row-count growth
 * to index 0; growth of the existing index-0 row never scrolls here
 * (reverse layout anchors the bottom during layout).
 */
internal fun nextFollow(
    prev: Boolean,
    isDragged: Boolean,
    isScrollInProgress: Boolean,
    totalItemsCount: Int,
    atContentEnd: Boolean,
): Boolean = when {
    isDragged -> false
    !isScrollInProgress && totalItemsCount > 0 && atContentEnd -> true
    else -> prev
}

/** Continuous fade peak for the composer scrim: 0 at the bottom,
 *  ramps to 1 over [fadePx] of distance-from-bottom. Drives the
 *  gradient alpha so pinned↔scrolled transitions ease instead of
 *  popping the gradient in/out. */
internal fun scrimPeakAlphaFor(distancePx: Int, fadePx: Int, hasItems: Boolean): Float {
    if (!hasItems || fadePx <= 0) return 0f
    val t = (distancePx.coerceAtLeast(0).toFloat() / fadePx.toFloat()).coerceIn(0f, 1f)
    return t * t * (3f - 2f * t)
}

/** True when the viewport shrank since the previous emission.
 *  [prevHeightPx] <= 0 (first emission) never counts as shrink. */
internal fun isViewportShrink(prevHeightPx: Int, heightPx: Int): Boolean =
    prevHeightPx > 0 && heightPx < prevHeightPx

/** True when the viewport grew since the previous emission.
 *  [prevHeightPx] <= 0 (first emission) never counts as growth. */
internal fun isViewportGrow(prevHeightPx: Int, heightPx: Int): Boolean =
    prevHeightPx > 0 && heightPx > prevHeightPx

/** Estimated px still below the viewport (reverse layout): the
 *  partially visible bottom row's overflow past the viewport end
 *  plus unseen rows below it (indices smaller than the bottom-most
 *  visible index) at the average visible row height.
 *  Used as the `animateScrollBy` magnitude toward the newest end —
 *  the interpolation must run 0→distance, so a huge sentinel value
 *  would spend the whole scroll on the first frame. Overshoot
 *  clamps at the content end. */
internal fun remainingScrollEstimatePx(
    listState: androidx.compose.foundation.lazy.LazyListState,
): Float {
    val info = listState.layoutInfo
    val bottomVisible = info.visibleItemsInfo.firstOrNull() ?: return 0f
    val avgSize = info.visibleItemsInfo.map { it.size }.average().toFloat().coerceAtLeast(1f)
    return remainingScrollEstimatePx(
        bottomVisibleIndex = bottomVisible.index,
        bottomVisibleSize = bottomVisible.size,
        bottomVisibleOffset = bottomVisible.offset,
        viewportEndOffset = info.viewportEndOffset,
        avgVisibleSizePx = avgSize,
    )
}

/** Pure core of [remainingScrollEstimatePx]: partially visible bottom
 *  row overflow plus unseen rows below at the average visible height. */
internal fun remainingScrollEstimatePx(
    bottomVisibleIndex: Int,
    bottomVisibleSize: Int,
    bottomVisibleOffset: Int,
    viewportEndOffset: Int,
    avgVisibleSizePx: Float,
): Float {
    val partial = (bottomVisibleOffset + bottomVisibleSize - viewportEndOffset).coerceAtLeast(0)
    val unseen = bottomVisibleIndex.coerceAtLeast(0)
    return partial + unseen * avgVisibleSizePx
}
