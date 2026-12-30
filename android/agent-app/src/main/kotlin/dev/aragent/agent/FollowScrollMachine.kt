package dev.aragent.agent

/** Bottom band within which a stopped user scroll re-pins to the newest end. */
internal const val FOLLOW_BOTTOM_HYSTERESIS_DP = 24

/** Follow machine state plus the pending detachment recorded by an upward user gesture. */
internal data class FollowScrollMachineState(
    val followState: FollowState = FollowState.PINNED_FOLLOW,
    val detachedFromBottom: Boolean = false,
)

/**
 * Records an upward user gesture while pinned: sets the detached flag and
 * never changes [followState]. Gestures while inspecting or interacting
 * need no flag; stopping a scroll decides the final state.
 */
internal fun FollowScrollMachineState.onGestureUp(): FollowScrollMachineState =
    if (followState == FollowState.PINNED_FOLLOW) {
        copy(detachedFromBottom = true)
    } else {
        this
    }

/**
 * Feeds one layout snapshot into the follow machine.
 *
 * Programmatic scrolls are ignored: they are not user intent. While a user
 * scroll is in progress the machine holds [FollowState.USER_INTERACTING]
 * without per-frame transitions. When scrolling stops, it settles exactly
 * once: back to [FollowState.PINNED_FOLLOW] when it stops at the content
 * end or within [bottomHysteresisPx] of it, otherwise to
 * [FollowState.USER_INSPECTING]. A pending gesture detachment also settles
 * on a non-scrolling frame when no in-progress frame was observed.
 */
internal fun FollowScrollMachineState.onLayoutFrame(
    isScrollInProgress: Boolean,
    isProgrammaticScroll: Boolean,
    atContentEnd: Boolean,
    distanceFromEndPx: Float,
    bottomHysteresisPx: Float,
): FollowScrollMachineState {
    val atBottom = atContentEnd || distanceFromEndPx <= bottomHysteresisPx
    return when {
        isProgrammaticScroll -> this
        isScrollInProgress -> copy(
            followState = FollowState.USER_INTERACTING,
            detachedFromBottom = detachedFromBottom ||
                followState == FollowState.USER_INSPECTING,
        )
        else -> onScrollStopped(atBottom)
    }
}

/** Settle-once transition for a stopped (non-programmatic) scroll frame. */
private fun FollowScrollMachineState.onScrollStopped(
    atBottom: Boolean,
): FollowScrollMachineState = when {
    followState == FollowState.USER_INTERACTING && atBottom ->
        FollowScrollMachineState()
    followState == FollowState.USER_INTERACTING -> FollowScrollMachineState(
        followState = FollowState.USER_INSPECTING,
        detachedFromBottom = true,
    )
    followState == FollowState.PINNED_FOLLOW && detachedFromBottom && atBottom ->
        copy(detachedFromBottom = false)
    followState == FollowState.PINNED_FOLLOW && detachedFromBottom ->
        FollowScrollMachineState(
            followState = FollowState.USER_INSPECTING,
            detachedFromBottom = true,
        )
    followState == FollowState.USER_INSPECTING && atBottom ->
        FollowScrollMachineState()
    else -> this
}
