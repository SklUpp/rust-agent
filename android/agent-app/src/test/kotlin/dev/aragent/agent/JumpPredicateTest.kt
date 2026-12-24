package dev.aragent.agent

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class JumpPredicateTest {

    @Test
    fun hiddenAtBottom() {
        assertFalse(shouldShowJumpToLatest(isLastItemFullyVisible = true, isLastItemVisible = true, distanceFromBottomPx = 0, viewportHeightPx = 800, totalItemsCount = 5))
        assertFalse(shouldShowJumpToLatest(isLastItemFullyVisible = true, isLastItemVisible = true, distanceFromBottomPx = -50, viewportHeightPx = 800, totalItemsCount = 5))
        // Partially visible but within one viewport: stays hidden (old behavior).
        assertFalse(shouldShowJumpToLatest(isLastItemFullyVisible = false, isLastItemVisible = true, distanceFromBottomPx = 800, viewportHeightPx = 800, totalItemsCount = 5))
    }

    @Test
    fun shownBeyondOneViewport() {
        assertTrue(shouldShowJumpToLatest(isLastItemFullyVisible = false, isLastItemVisible = true, distanceFromBottomPx = 801, viewportHeightPx = 800, totalItemsCount = 9))
    }

    @Test
    fun shownWhenLastItemNotVisible() {
        assertTrue(shouldShowJumpToLatest(isLastItemFullyVisible = false, isLastItemVisible = false, distanceFromBottomPx = 0, viewportHeightPx = 800, totalItemsCount = 3))
    }

    @Test
    fun hiddenWithoutViewport() {
        assertFalse(shouldShowJumpToLatest(isLastItemFullyVisible = false, isLastItemVisible = false, distanceFromBottomPx = Int.MAX_VALUE, viewportHeightPx = 0, totalItemsCount = 3))
    }

    @Test
    fun hiddenForEmptyList() {
        assertFalse(shouldShowJumpToLatest(isLastItemFullyVisible = false, isLastItemVisible = false, distanceFromBottomPx = Int.MAX_VALUE, viewportHeightPx = 800, totalItemsCount = 0))
    }

    @Test
    fun heldSteadyWhileScrolling() {
        // Hysteresis: mid-fling frames keep the previous state instead of
        // flapping on the partially-visible edge crossing.
        assertTrue(
            shouldShowJumpToLatest(
                isLastItemFullyVisible = false, isLastItemVisible = true,
                distanceFromBottomPx = 10, viewportHeightPx = 800, totalItemsCount = 5,
                isScrollInProgress = true, previouslyShown = true,
            ),
        )
        assertFalse(
            shouldShowJumpToLatest(
                isLastItemFullyVisible = false, isLastItemVisible = false,
                distanceFromBottomPx = Int.MAX_VALUE, viewportHeightPx = 800, totalItemsCount = 5,
                isScrollInProgress = true, previouslyShown = false,
            ),
        )
    }

    @Test
    fun hysteresisBandOnceShown() {
        // Once shown, the pill stays until within a quarter viewport.
        assertTrue(
            shouldShowJumpToLatest(
                isLastItemFullyVisible = false, isLastItemVisible = true,
                distanceFromBottomPx = 201, viewportHeightPx = 800, totalItemsCount = 5,
                previouslyShown = true,
            ),
        )
        assertFalse(
            shouldShowJumpToLatest(
                isLastItemFullyVisible = false, isLastItemVisible = true,
                distanceFromBottomPx = 200, viewportHeightPx = 800, totalItemsCount = 5,
                previouslyShown = true,
            ),
        )
    }

    @Test
    fun completionHapticOnlyAfterLongWorkingTurn() {
        assertTrue(shouldPlayCompletionHaptic(workingStartedAtMs = 0L, nowMs = 30_000L))
        assertTrue(shouldPlayCompletionHaptic(workingStartedAtMs = 0L, nowMs = 45_000L))
        assertFalse(shouldPlayCompletionHaptic(workingStartedAtMs = 0L, nowMs = 29_999L))
        assertFalse(shouldPlayCompletionHaptic(workingStartedAtMs = null, nowMs = 60_000L))
    }
}
