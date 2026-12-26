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
                prev = true, isDragged = true, isScrollInProgress = true,
                totalItemsCount = 5, atContentEnd = false,
            ),
        )
        assertTrue(
            nextFollow(
                prev = false, isDragged = false, isScrollInProgress = false,
                totalItemsCount = 5, atContentEnd = true,
            ),
        )
    }

    @Test
    fun followKeepsPreviousWhileScrollingOrEmpty() {
        // Mid-scroll at the end: no restore until the scroll settles.
        assertFalse(
            nextFollow(
                prev = false, isDragged = false, isScrollInProgress = true,
                totalItemsCount = 5, atContentEnd = true,
            ),
        )
        // Empty list never follows.
        assertTrue(
            nextFollow(
                prev = true, isDragged = false, isScrollInProgress = false,
                totalItemsCount = 0, atContentEnd = true,
            ),
        )
        // Idle away from the end keeps previous state.
        assertFalse(
            nextFollow(
                prev = false, isDragged = false, isScrollInProgress = false,
                totalItemsCount = 5, atContentEnd = false,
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
