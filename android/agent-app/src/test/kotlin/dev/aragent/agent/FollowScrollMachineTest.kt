package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

private const val HYSTERESIS_PX = 24f
private const val FAR_FROM_BOTTOM_PX = 480f

private fun FollowScrollMachineState.frame(
    isScrollInProgress: Boolean,
    atContentEnd: Boolean = false,
    distanceFromEndPx: Float = FAR_FROM_BOTTOM_PX,
    isProgrammaticScroll: Boolean = false,
): FollowScrollMachineState = onLayoutFrame(
    isScrollInProgress = isScrollInProgress,
    isProgrammaticScroll = isProgrammaticScroll,
    atContentEnd = atContentEnd,
    distanceFromEndPx = distanceFromEndPx,
    bottomHysteresisPx = HYSTERESIS_PX,
)

class FollowScrollMachineTest {

    @Test
    fun thirtyFrameSwipeTransitionsExactlyTwice() {
        var machine = FollowScrollMachineState()
        var transitions = 0
        fun apply(next: FollowScrollMachineState) {
            if (next.followState != machine.followState) transitions++
            machine = next
        }

        apply(machine.onGestureUp())
        assertEquals(FollowState.PINNED_FOLLOW, machine.followState)
        assertTrue(machine.detachedFromBottom)
        assertEquals(0, transitions)

        repeat(30) { apply(machine.frame(isScrollInProgress = true)) }
        assertEquals(FollowState.USER_INTERACTING, machine.followState)
        assertEquals(1, transitions)

        apply(machine.frame(isScrollInProgress = false))
        assertEquals(FollowState.USER_INSPECTING, machine.followState)
        assertEquals(2, transitions)

        repeat(5) { apply(machine.frame(isScrollInProgress = false)) }
        assertEquals(2, transitions)
    }

    @Test
    fun pinnedUndetachedStoppedFarFrameStaysPinned() {
        // Growth alone never unpins: a pinned, never-detached machine
        // fed stopped far-from-bottom frames (content grew) stays pinned.
        val settled = FollowScrollMachineState()
            .frame(isScrollInProgress = false)
            .frame(isScrollInProgress = false)
        assertEquals(FollowState.PINNED_FOLLOW, settled.followState)
        assertFalse(settled.detachedFromBottom)
    }

    @Test
    fun interactingProgrammaticFramesDoNotSettle() {
        val interacting = FollowScrollMachineState()
            .onGestureUp()
            .frame(isScrollInProgress = true)
        assertEquals(FollowState.USER_INTERACTING, interacting.followState)

        val stillInteracting = interacting
            .frame(isScrollInProgress = false, isProgrammaticScroll = true)
        assertEquals(FollowState.USER_INTERACTING, stillInteracting.followState)

        val settled = stillInteracting.frame(isScrollInProgress = false)
        assertEquals(FollowState.USER_INSPECTING, settled.followState)
    }

    @Test
    fun stopWithinBottomHysteresisRepinsAndBeyondDetaches() {
        val nearBottom = FollowScrollMachineState()
            .onGestureUp()
            .frame(isScrollInProgress = true)
            .frame(isScrollInProgress = false, distanceFromEndPx = HYSTERESIS_PX)
        assertEquals(FollowState.PINNED_FOLLOW, nearBottom.followState)
        assertFalse(nearBottom.detachedFromBottom)

        val beyondBand = FollowScrollMachineState()
            .onGestureUp()
            .frame(isScrollInProgress = true)
            .frame(isScrollInProgress = false, distanceFromEndPx = HYSTERESIS_PX + 1f)
        assertEquals(FollowState.USER_INSPECTING, beyondBand.followState)
        assertTrue(beyondBand.detachedFromBottom)

        val atContentEnd = FollowScrollMachineState()
            .onGestureUp()
            .frame(isScrollInProgress = true)
            .frame(isScrollInProgress = false, atContentEnd = true)
        assertEquals(FollowState.PINNED_FOLLOW, atContentEnd.followState)
        assertFalse(atContentEnd.detachedFromBottom)
    }

    @Test
    fun inspectingScrollNearBottomRepins() {
        val inspecting = FollowScrollMachineState()
            .onGestureUp()
            .frame(isScrollInProgress = true)
            .frame(isScrollInProgress = false)
        assertEquals(FollowState.USER_INSPECTING, inspecting.followState)

        val repinned = inspecting
            .frame(isScrollInProgress = true)
            .frame(isScrollInProgress = false, distanceFromEndPx = HYSTERESIS_PX / 2f)
        assertEquals(FollowState.PINNED_FOLLOW, repinned.followState)
        assertFalse(repinned.detachedFromBottom)
    }

    @Test
    fun programmaticScrollDoesNotEnterInteracting() {
        val state = FollowScrollMachineState()
            .onGestureUp()
            .frame(isScrollInProgress = true, isProgrammaticScroll = true)
        assertEquals(FollowState.PINNED_FOLLOW, state.followState)
        assertTrue(state.detachedFromBottom)
    }

    @Test
    fun inspectingStoppedFrameAtBottomRepins() {
        val inspecting = FollowScrollMachineState(
            followState = FollowState.USER_INSPECTING,
            detachedFromBottom = true,
        )
        val repinned = inspecting.frame(
            isScrollInProgress = false,
            distanceFromEndPx = HYSTERESIS_PX / 2f,
        )
        assertEquals(FollowState.PINNED_FOLLOW, repinned.followState)
        assertFalse(repinned.detachedFromBottom)

        val atEnd = inspecting.frame(isScrollInProgress = false, atContentEnd = true)
        assertEquals(FollowState.PINNED_FOLLOW, atEnd.followState)
    }

    @Test
    fun pinnedDetachedStoppedFrameSettlesWithoutScrollFrames() {
        val detached = FollowScrollMachineState().onGestureUp()
        val atBottom = detached.frame(
            isScrollInProgress = false,
            distanceFromEndPx = HYSTERESIS_PX,
        )
        assertEquals(FollowState.PINNED_FOLLOW, atBottom.followState)
        assertFalse(atBottom.detachedFromBottom)

        val far = detached.frame(isScrollInProgress = false)
        assertEquals(FollowState.USER_INSPECTING, far.followState)
        assertTrue(far.detachedFromBottom)
    }

    @Test
    fun toolToggleInspectPinSurvivesLayoutFrames() {
        // ATT-24 wave 1.2 seam: expanding/collapsing a tool card sets
        // USER_INSPECTING + detached BEFORE the state flip; subsequent
        // layout frames (incl. programmatic compensation) must not
        // yank the feed back to pinned while far from the bottom.
        val toggled = FollowScrollMachineState(
            followState = FollowState.USER_INSPECTING,
            detachedFromBottom = true,
        )
        val afterProgrammatic = toggled.frame(
            isScrollInProgress = false,
            isProgrammaticScroll = true,
        )
        assertEquals(FollowState.USER_INSPECTING, afterProgrammatic.followState)

        val afterSettled = afterProgrammatic.frame(isScrollInProgress = false)
        assertEquals(FollowState.USER_INSPECTING, afterSettled.followState)
        assertTrue(afterSettled.detachedFromBottom)
    }
}
