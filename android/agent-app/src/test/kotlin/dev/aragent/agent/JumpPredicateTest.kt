package dev.aragent.agent

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class JumpPredicateTest {

    @Test
    fun hiddenAtBottom() {
        assertFalse(shouldShowJumpToLatest(isLastItemVisible = true, distanceFromBottomPx = 0, viewportHeightPx = 800, totalItemsCount = 5))
        assertFalse(shouldShowJumpToLatest(isLastItemVisible = true, distanceFromBottomPx = -50, viewportHeightPx = 800, totalItemsCount = 5))
        assertFalse(shouldShowJumpToLatest(isLastItemVisible = true, distanceFromBottomPx = 800, viewportHeightPx = 800, totalItemsCount = 5))
    }

    @Test
    fun shownBeyondOneViewport() {
        assertTrue(shouldShowJumpToLatest(isLastItemVisible = true, distanceFromBottomPx = 801, viewportHeightPx = 800, totalItemsCount = 9))
    }

    @Test
    fun shownWhenLastItemNotVisible() {
        assertTrue(shouldShowJumpToLatest(isLastItemVisible = false, distanceFromBottomPx = 0, viewportHeightPx = 800, totalItemsCount = 3))
    }

    @Test
    fun hiddenWithoutViewport() {
        assertFalse(shouldShowJumpToLatest(isLastItemVisible = false, distanceFromBottomPx = Int.MAX_VALUE, viewportHeightPx = 0, totalItemsCount = 3))
    }

    @Test
    fun hiddenForEmptyList() {
        assertFalse(shouldShowJumpToLatest(isLastItemVisible = false, distanceFromBottomPx = Int.MAX_VALUE, viewportHeightPx = 800, totalItemsCount = 0))
    }
}
