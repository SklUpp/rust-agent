package dev.aragent.agent

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatScrollPolicyTest {

    @Test
    fun followSnapOnlyOnActiveTurnRevisionChange() {
        // Structural change during an active, followed turn snaps.
        assertTrue(
            shouldSnapFollowOnRevision(
                prevRevision = 1L, newRevision = 2L,
                followState = FollowState.PINNED_FOLLOW,
                running = true, programmaticScroll = false,
            ),
        )
        // Turn end never snaps, even if the revision changed in the
        // same emission as finalization.
        assertFalse(
            shouldSnapFollowOnRevision(
                prevRevision = 1L, newRevision = 2L,
                followState = FollowState.PINNED_FOLLOW,
                running = false, programmaticScroll = false,
            ),
        )
        // No baseline, no change, not pinned, or already under a
        // programmatic scroll: no snap either.
        assertFalse(
            shouldSnapFollowOnRevision(
                prevRevision = null, newRevision = 2L,
                followState = FollowState.PINNED_FOLLOW,
                running = true, programmaticScroll = false,
            ),
        )
        assertFalse(
            shouldSnapFollowOnRevision(
                prevRevision = 2L, newRevision = 2L,
                followState = FollowState.PINNED_FOLLOW,
                running = true, programmaticScroll = false,
            ),
        )
        assertFalse(
            shouldSnapFollowOnRevision(
                prevRevision = 1L, newRevision = 2L,
                followState = FollowState.USER_INSPECTING,
                running = true, programmaticScroll = false,
            ),
        )
        assertFalse(
            shouldSnapFollowOnRevision(
                prevRevision = 1L, newRevision = 2L,
                followState = FollowState.USER_INTERACTING,
                running = true, programmaticScroll = false,
            ),
        )
        assertFalse(
            shouldSnapFollowOnRevision(
                prevRevision = 1L, newRevision = 2L,
                followState = FollowState.PINNED_FOLLOW,
                running = true, programmaticScroll = true,
            ),
        )
    }

    @Test
    fun pinnedFollowOnlyLeavesOnGestureOrInteraction() {
        // Content growth and viewport resizes are system events, never
        // inputs: with gestureUp=false, interacting=false the pinned
        // state stays pinned even as growth/resize-shaped layout
        // fields change (atEnd toggles, stickEnter fires).
        assertEquals(
            FollowState.PINNED_FOLLOW,
            resolveFollowState(
                FollowState.PINNED_FOLLOW,
                explicitPin = false,
                gestureUp = false,
                atEnd = false,
                interacting = false,
                stickEnter = false,
            ),
        )
        assertEquals(
            FollowState.PINNED_FOLLOW,
            resolveFollowState(
                FollowState.PINNED_FOLLOW,
                atEnd = true,
                stickEnter = true,
            ),
        )
        // Gesture up leaves for inspection.
        assertEquals(
            FollowState.USER_INSPECTING,
            resolveFollowState(FollowState.PINNED_FOLLOW, gestureUp = true),
        )
        // Interaction parks the state; closing restores the previous
        // non-interacting state.
        assertEquals(
            FollowState.USER_INTERACTING,
            resolveFollowState(FollowState.PINNED_FOLLOW, interacting = true),
        )
        assertEquals(
            FollowState.USER_INTERACTING,
            resolveFollowState(FollowState.USER_INSPECTING, interacting = true),
        )
        assertEquals(
            FollowState.PINNED_FOLLOW,
            resolveFollowState(
                FollowState.USER_INTERACTING,
                interacting = false,
                previous = FollowState.PINNED_FOLLOW,
            ),
        )
        assertEquals(
            FollowState.USER_INSPECTING,
            resolveFollowState(
                FollowState.USER_INTERACTING,
                interacting = false,
                previous = FollowState.USER_INSPECTING,
            ),
        )
    }

    @Test
    fun interactingRestoreRepinsAtEndOrStickEnter() {
        // Restoring inspection still re-pins if the list meanwhile
        // reached the end or entered the stick band.
        assertEquals(
            FollowState.PINNED_FOLLOW,
            resolveFollowState(
                FollowState.USER_INTERACTING,
                interacting = false,
                atEnd = true,
                previous = FollowState.USER_INSPECTING,
            ),
        )
        assertEquals(
            FollowState.PINNED_FOLLOW,
            resolveFollowState(
                FollowState.USER_INTERACTING,
                interacting = false,
                stickEnter = true,
                previous = FollowState.USER_INSPECTING,
            ),
        )
    }

    @Test
    fun inspectingRePinsOnEndStickEnterOrExplicitPin() {
        assertEquals(
            FollowState.USER_INSPECTING,
            resolveFollowState(FollowState.USER_INSPECTING),
        )
        assertEquals(
            FollowState.USER_INSPECTING,
            resolveFollowState(FollowState.USER_INSPECTING, gestureUp = true),
        )
        assertEquals(
            FollowState.PINNED_FOLLOW,
            resolveFollowState(FollowState.USER_INSPECTING, atEnd = true),
        )
        assertEquals(
            FollowState.PINNED_FOLLOW,
            resolveFollowState(FollowState.USER_INSPECTING, stickEnter = true),
        )
        assertEquals(
            FollowState.PINNED_FOLLOW,
            resolveFollowState(FollowState.USER_INSPECTING, explicitPin = true),
        )
        assertEquals(
            FollowState.PINNED_FOLLOW,
            resolveFollowState(
                FollowState.USER_INSPECTING,
                gestureUp = true,
                explicitPin = true,
            ),
        )
        // Explicit pin (send/FAB/session open) wins from every state.
        assertEquals(
            FollowState.PINNED_FOLLOW,
            resolveFollowState(
                FollowState.USER_INTERACTING,
                explicitPin = true,
                interacting = true,
                previous = FollowState.USER_INSPECTING,
            ),
        )
    }

    @Test
    fun programmaticGuardCountsNesting() {
        val guard = ProgrammaticScrollGuard()
        assertFalse(guard.isProgrammatic)
        guard.begin()
        guard.begin()
        assertEquals(2, guard.count)
        assertTrue(guard.isProgrammatic)
        guard.end()
        assertTrue(guard.isProgrammatic)
        guard.end()
        assertFalse(guard.isProgrammatic)
        assertEquals(0, guard.count)
    }

    @Test
    fun programmaticGuardWrapsBlockAndRestoresOnThrow() = runBlocking {
        val guard = ProgrammaticScrollGuard()
        var inside = false
        guard.withProgrammaticScroll { inside = guard.isProgrammatic }
        assertTrue(inside)
        assertFalse(guard.isProgrammatic)

        try {
            guard.withProgrammaticScroll { throw IllegalStateException("boom") }
        } catch (expected: IllegalStateException) {
            assertEquals("boom", expected.message)
        }
        assertFalse(guard.isProgrammatic)
        assertEquals(0, guard.count)
    }
}
