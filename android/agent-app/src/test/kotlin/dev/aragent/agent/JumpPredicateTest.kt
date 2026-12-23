package dev.aragent.agent

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class JumpPredicateTest {

    @Test
    fun hiddenAtBottom() {
        assertFalse(shouldShowJumpToLatest(isLastItemVisible = true, distanceFromBottomPx = 0, viewportHeightPx = 800))
        assertFalse(shouldShowJumpToLatest(isLastItemVisible = true, distanceFromBottomPx = 800, viewportHeightPx = 800))
    }

    @Test
    fun shownBeyondOneViewport() {
        assertTrue(shouldShowJumpToLatest(isLastItemVisible = true, distanceFromBottomPx = 801, viewportHeightPx = 800))
    }

    @Test
    fun shownWhenLastItemNotVisible() {
        assertTrue(shouldShowJumpToLatest(isLastItemVisible = false, distanceFromBottomPx = 0, viewportHeightPx = 800))
    }

    @Test
    fun hiddenWithoutViewport() {
        assertFalse(shouldShowJumpToLatest(isLastItemVisible = false, distanceFromBottomPx = Int.MAX_VALUE, viewportHeightPx = 0))
    }
}
