package dev.aragent.agent

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatScrollPolicyTest {

    @Test
    fun followClearsOnDragAndRestoresAtContentEnd() {
        assertFalse(
            nextFollow(
                prev = true, distancePx = 900, atContentEnd = false,
                hasItems = true, isScrollInProgress = true, isDragged = true,
                stickEnterPx = 160,
            ),
        )
        assertTrue(
            nextFollow(
                prev = false, distancePx = 0, atContentEnd = true,
                hasItems = true, stickEnterPx = 160,
            ),
        )
    }

    @Test
    fun followKeepsPreviousWhileScrollingOrEmpty() {
        // Scroll reaching the content end pins immediately (merged
        // stick semantics: at-end wins over the user-scroll clear).
        assertTrue(
            nextFollow(
                prev = false, distancePx = 0, atContentEnd = true,
                hasItems = true, isScrollInProgress = true,
                stickEnterPx = 160,
            ),
        )
        // Empty list never follows.
        assertFalse(
            nextFollow(
                prev = true, distancePx = 0, atContentEnd = true,
                hasItems = false, stickEnterPx = 160,
            ),
        )
        // Idle away from the end keeps previous state.
        assertFalse(
            nextFollow(
                prev = false, distancePx = 900, atContentEnd = false,
                hasItems = true, stickEnterPx = 160,
            ),
        )
    }


    @Test
    fun followSnapOnlyOnActiveTurnRevisionChange() {
        // Structural change during an active, followed turn snaps.
        assertTrue(
            shouldSnapFollowOnRevision(
                prevRevision = 1L, newRevision = 2L, follow = true,
                running = true, programmaticScroll = false,
            ),
        )
        // Turn end never snaps, even if the revision changed in the
        // same emission as finalization (dock-to-card handoff must
        // not refocus to the very bottom).
        assertFalse(
            shouldSnapFollowOnRevision(
                prevRevision = 1L, newRevision = 2L, follow = true,
                running = false, programmaticScroll = false,
            ),
        )
        // No baseline, no change, not following, or already under a
        // programmatic scroll: no snap either.
        assertFalse(
            shouldSnapFollowOnRevision(
                prevRevision = null, newRevision = 2L, follow = true,
                running = true, programmaticScroll = false,
            ),
        )
        assertFalse(
            shouldSnapFollowOnRevision(
                prevRevision = 2L, newRevision = 2L, follow = true,
                running = true, programmaticScroll = false,
            ),
        )
        assertFalse(
            shouldSnapFollowOnRevision(
                prevRevision = 1L, newRevision = 2L, follow = false,
                running = true, programmaticScroll = false,
            ),
        )
        assertFalse(
            shouldSnapFollowOnRevision(
                prevRevision = 1L, newRevision = 2L, follow = true,
                running = true, programmaticScroll = true,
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
