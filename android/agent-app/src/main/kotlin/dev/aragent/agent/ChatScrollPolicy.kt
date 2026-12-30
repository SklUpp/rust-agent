package dev.aragent.agent

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/*
 * Scroll policy for the forward-layout chat feed, extracted from
 * composition so the follow/jump decisions are pure, testable
 * functions. The screen only collects layout snapshots, feeds them
 * through these functions, and performs the resulting scroll calls.
 */

/** Follow machine state (design doc §2). [PINNED_FOLLOW] tracks the
 *  newest end through content growth and viewport resizes; only real
 *  user intent leaves it. */
internal enum class FollowState {
    PINNED_FOLLOW,
    USER_INSPECTING,
    USER_INTERACTING,
}

/**
 * Pure follow-state transition (design doc §2). Growth, content size
 * changes, and viewport height changes (IME/window resize) are system
 * events and are deliberately NOT inputs here: they never unpin.
 *
 * - [explicitPin] (send, FAB tap, session open) always re-pins. The
 *   screen now calls this only with `explicitPin = true`; scroll-driven
 *   transitions live in `FollowScrollMachineState.onLayoutFrame`, and
 *   the remaining branches stay as the pure reference pinned by tests.
 * - [interacting] (menu open / active interaction) parks the state in
 *   [FollowState.USER_INTERACTING]; when interaction ends the previous
 *   non-interacting state is restored, unless the list has since
 *   reached the end or entered the stick band.
 * - [gestureUp] leaves [FollowState.PINNED_FOLLOW] for inspection.
 * - [atEnd] (!canScrollForward) and [stickEnter] (drag settled within
 *   the stick band) re-pin an inspecting feed.
 */
internal fun resolveFollowState(
    current: FollowState,
    explicitPin: Boolean = false,
    gestureUp: Boolean = false,
    atEnd: Boolean = false,
    interacting: Boolean = false,
    stickEnter: Boolean = false,
    previous: FollowState = FollowState.PINNED_FOLLOW,
): FollowState = when {
    explicitPin -> FollowState.PINNED_FOLLOW
    interacting -> FollowState.USER_INTERACTING
    current == FollowState.USER_INTERACTING -> {
        val restored = previous.takeIf { it != FollowState.USER_INTERACTING }
            ?: FollowState.PINNED_FOLLOW
        if (restored == FollowState.PINNED_FOLLOW || atEnd || stickEnter) {
            FollowState.PINNED_FOLLOW
        } else {
            restored
        }
    }
    current == FollowState.PINNED_FOLLOW -> {
        if (gestureUp) FollowState.USER_INSPECTING else FollowState.PINNED_FOLLOW
    }
    else -> if (atEnd || stickEnter) FollowState.PINNED_FOLLOW else FollowState.USER_INSPECTING
}

/** One layout snapshot for the follow machine and jump-pill decisions
 *  (forward layout: chronological rows, newest last). */
internal data class FeedLayoutSnapshot(
    val totalItemsCount: Int,
    /** Estimated distance from the viewport end to the content end
     *  (partial bottom-row overflow plus unseen rows below). */
    val distanceFromEndPx: Float,
    val viewportEndOffset: Int,
    val viewportHeightPx: Int,
    val isScrollInProgress: Boolean = false,
    /** Captured inside the snapshotFlow (snapshot state): newest end
     *  at emission time. Forward layout: at the end = cannot scroll
     *  forward toward the last item. */
    val atContentEnd: Boolean = false,
    /** Programmatic-scroll flag captured inside the snapshot: the
     *  collector must not read it live after programmatic finally
     *  blocks already reset it (conflated emission race). */
    val isProgrammaticScroll: Boolean = false,
)

/**
 * Reference-counted programmatic-scroll guard for the follow machine:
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

/** Scroll-down FAB visibility threshold: shown only when the feed is
 *  scrolled more than this distance from the bottom. */
internal const val JUMP_TO_LATEST_THRESHOLD_DP = 240

/**
 * Effective FAB distance threshold: the 240dp base or one full viewport,
 * whichever is smaller, so the FAB appears only past >240dp or >1 screen
 * of unseen feed.
 */
internal fun scrollFabThresholdPx(baseThresholdPx: Float, viewportHeightPx: Float): Float =
    if (viewportHeightPx > 0f) minOf(baseThresholdPx, viewportHeightPx) else baseThresholdPx

/**
 * Jump-to-latest pill visibility (design doc §8): hidden while pinned
 * at the end; shown once the feed is away from the end by more than
 * [thresholdPx] (240dp or one viewport at the call site), held steady
 * while a scroll is in progress so a fast fling crossing the threshold
 * does not flap the pill.
 */
internal fun shouldShowJumpToLatest(
    followState: FollowState,
    distanceFromEndPx: Float,
    thresholdPx: Float,
    totalItemsCount: Int,
    isScrollInProgress: Boolean = false,
    previouslyShown: Boolean = false,
): Boolean = when {
    totalItemsCount <= 0 || thresholdPx <= 0f -> false
    followState == FollowState.PINNED_FOLLOW -> false
    isScrollInProgress -> previouslyShown
    else -> distanceFromEndPx > thresholdPx
}

/**
 * Gate for the data-revision follow snap (the revision effect in
 * the chat screen): snap to the newest end only on a real revision
 * change while pinned and running. Turn end ([running] = false)
 * never snaps — any idle-time revision change (late summary,
 * finalized-append sync) must leave the anchored viewport alone
 * instead of refocusing to the very bottom. Programmatic scrolls
 * never re-enter the snap.
 */
internal fun shouldSnapFollowOnRevision(
    prevRevision: Long?,
    newRevision: Long,
    followState: FollowState,
    running: Boolean,
    programmaticScroll: Boolean,
): Boolean =
    prevRevision != null && prevRevision != newRevision &&
        followState == FollowState.PINNED_FOLLOW && running && !programmaticScroll

/** Continuous fade peak for the composer scrim: 0 at the bottom,
 *  ramps to 1 over [fadePx] of distance-from-bottom. Drives the
 *  gradient alpha so pinned↔scrolled transitions ease instead of
 *  popping the gradient in/out. */
internal fun scrimPeakAlphaFor(distancePx: Int, fadePx: Int, hasItems: Boolean): Float {
    if (!hasItems || fadePx <= 0) return 0f
    val t = (distancePx.coerceAtLeast(0).toFloat() / fadePx.toFloat()).coerceIn(0f, 1f)
    return t * t * (3f - 2f * t)
}

/** Forward-layout distance from the viewport end to the estimated
 *  content end: the visible bottom edge past the viewport end (a
 *  partially visible last row) plus estimated height of rows after
 *  the last visible one. Zero means the content end sits at the
 *  viewport end. */
internal fun distanceFromEndPx(
    viewportEndOffset: Int,
    lastVisibleBottomPx: Int,
    unseenBelowHeightPx: Float = 0f,
): Float =
    (lastVisibleBottomPx - viewportEndOffset).coerceAtLeast(0).toFloat() +
        unseenBelowHeightPx.coerceAtLeast(0f)

/** Estimated px from the viewport end to the content end in forward
 *  layout: the partially visible last row's overflow plus unseen rows
 *  after the last visible index at the average visible row height.
 *  Used as distance for the pin effect, FAB threshold, and scrim. */
internal fun remainingScrollEstimatePx(
    listState: LazyListState,
): Float {
    val info = listState.layoutInfo
    val lastVisible = info.visibleItemsInfo.lastOrNull() ?: return 0f
    val avgSize = info.visibleItemsInfo.map { it.size }.average().toFloat().coerceAtLeast(1f)
    return remainingScrollEstimatePx(
        lastVisibleIndex = lastVisible.index,
        lastVisibleSize = lastVisible.size,
        lastVisibleOffset = lastVisible.offset,
        viewportEndOffset = info.viewportEndOffset,
        totalItemsCount = info.totalItemsCount,
        avgVisibleSizePx = avgSize,
    )
}

/** Pure core of [remainingScrollEstimatePx] (forward layout): last
 *  visible row overflow plus rows after it at the average visible
 *  height. */
internal fun remainingScrollEstimatePx(
    lastVisibleIndex: Int,
    lastVisibleSize: Int,
    lastVisibleOffset: Int,
    viewportEndOffset: Int,
    totalItemsCount: Int,
    avgVisibleSizePx: Float,
): Float {
    if (lastVisibleIndex < 0) return 0f
    val partial = (lastVisibleOffset + lastVisibleSize - viewportEndOffset).coerceAtLeast(0)
    val unseen = (totalItemsCount - (lastVisibleIndex + 1)).coerceAtLeast(0)
    return partial + unseen * avgVisibleSizePx
}
