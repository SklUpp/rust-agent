package dev.aragent.agent

import org.junit.Assert.assertEquals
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

    @Test
    fun stickClearsWhenScrolledUpAndStopped() {
        // Regression: last item below fold, no scroll in progress — old
        // branches never cleared stale-true stick in this state.
        assertFalse(
            nextStickToBottom(
                prev = true, distancePx = Int.MAX_VALUE, atContentEnd = false,
                hasItems = true, isLastItemVisible = false,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
        // Last item visible but beyond exit distance also clears.
        assertFalse(
            nextStickToBottom(
                prev = true, distancePx = 321, atContentEnd = false,
                hasItems = true, isLastItemVisible = true,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
    }

    @Test
    fun stickPinsNearBottomAndAtContentEnd() {
        assertTrue(
            nextStickToBottom(
                prev = false, distancePx = 100, atContentEnd = false,
                hasItems = true, isLastItemVisible = true,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
        assertTrue(
            nextStickToBottom(
                prev = false, distancePx = -50, atContentEnd = false,
                hasItems = true, isLastItemVisible = true,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
        assertTrue(
            nextStickToBottom(
                prev = false, distancePx = 0, atContentEnd = true,
                hasItems = true, isLastItemVisible = true,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
    }

    @Test
    fun stickDeadZoneKeepsPreviousBothWays() {
        assertTrue(
            nextStickToBottom(
                prev = true, distancePx = 200, atContentEnd = false,
                hasItems = true, isLastItemVisible = true,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
        assertFalse(
            nextStickToBottom(
                prev = false, distancePx = 200, atContentEnd = false,
                hasItems = true, isLastItemVisible = true,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
    }

    @Test
    fun stickClearsWhileDraggingInDeadZone() {
        // Regression (ReviewerScrollA P1): upward drag leaving a tall last
        // row visible inside the dead zone must clear stick, or finger-lift
        // snaps back. Near-bottom (<= enter) stays pinned even mid-drag.
        assertFalse(
            nextStickToBottom(
                prev = true, distancePx = 200, atContentEnd = false,
                hasItems = true, isLastItemVisible = true, isScrollInProgress = true,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
        assertTrue(
            nextStickToBottom(
                prev = false, distancePx = 100, atContentEnd = false,
                hasItems = true, isLastItemVisible = true, isScrollInProgress = true,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
    }

    @Test
    fun streamingTailTrailingNewline() {
        assertEquals("b\nc", streamingTailLines("a\nb\nc\n", maxLines = 2))
        val many = (1..20).joinToString("\n") { "line$it" }
        assertEquals((9..20).joinToString("\n") { "line$it" }, streamingTailLines(many + "\n"))
    }

    @Test
    fun stickEmptyListIsFalse() {
        assertFalse(
            nextStickToBottom(
                prev = true, distancePx = 0, atContentEnd = true,
                hasItems = false, isLastItemVisible = false,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
    }

    @Test
    fun streamingTailKeepsLastLines() {
        assertEquals("", streamingTailLines(""))
        assertEquals("a\nb", streamingTailLines("a\nb"))
        assertEquals("b\nc", streamingTailLines("a\nb\nc", maxLines = 2))
        val many = (1..20).joinToString("\n") { "line$it" }
        assertEquals((9..20).joinToString("\n") { "line$it" }, streamingTailLines(many))
        assertEquals("", streamingTailLines("a\nb", maxLines = 0))
    }

    @Test
    fun scrimAlphaFadesInOverLast15dp() {
        // fade zone 15px (the 15dp threshold at 1x density): 0 at bottom,
        // smoothstep midpoint at 7.5px, full at >=15px.
        assertEquals(0f, scrimAlphaFor(distancePx = -40, fadePx = 15, hasItems = true), 0.001f)
        assertEquals(0f, scrimAlphaFor(distancePx = 0, fadePx = 15, hasItems = true), 0.001f)
        assertEquals(0.5f, scrimAlphaFor(distancePx = 7, fadePx = 15, hasItems = true), 0.05f)
        assertEquals(1f, scrimAlphaFor(distancePx = 15, fadePx = 15, hasItems = true), 0.001f)
        assertEquals(1f, scrimAlphaFor(distancePx = 400, fadePx = 15, hasItems = true), 0.001f)
        assertEquals(0f, scrimAlphaFor(distancePx = 400, fadePx = 15, hasItems = false), 0.001f)
        assertEquals(0f, scrimAlphaFor(distancePx = 400, fadePx = 0, hasItems = true), 0.001f)
    }
}
