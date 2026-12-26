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
    fun stickKeepsPinWhileIdleFarFromBottom() {
        // Idle (no user scroll): distance/visibility never unpin —
        // in-place growth of the last row (streaming output) pushes
        // distance past exit without user intent. Only an active
        // user scroll clears (stickClearsWhileDraggingInDeadZone).
        assertTrue(
            nextStickToBottom(
                prev = true, distancePx = Int.MAX_VALUE, atContentEnd = false,
                hasItems = true, isLastItemVisible = false,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
        assertTrue(
            nextStickToBottom(
                prev = true, distancePx = 321, atContentEnd = false,
                hasItems = true, isLastItemVisible = true,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
        // Unpinned stays unpinned while idle far from the bottom.
        assertFalse(
            nextStickToBottom(
                prev = false, distancePx = 900, atContentEnd = false,
                hasItems = true, isLastItemVisible = true,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
    }

    @Test
    fun viewportShrinkUsesPreviousEmission() {
        assertFalse(isViewportShrink(prevHeightPx = 0, heightPx = 500))
        assertFalse(isViewportShrink(prevHeightPx = 500, heightPx = 500))
        assertFalse(isViewportShrink(prevHeightPx = 500, heightPx = 700))
        assertTrue(isViewportShrink(prevHeightPx = 700, heightPx = 500))
        // Repeated emission at the shrunk height is not a new shrink
        // (collector stores previous emission, not a running max).
        assertFalse(isViewportShrink(prevHeightPx = 500, heightPx = 500))
    }

    @Test
    fun viewportGrowDoesNotRepinUnpinnedReader() {
        assertFalse(isViewportGrow(prevHeightPx = 0, heightPx = 500))
        assertFalse(isViewportGrow(prevHeightPx = 500, heightPx = 500))
        assertFalse(isViewportGrow(prevHeightPx = 700, heightPx = 500))
        assertTrue(isViewportGrow(prevHeightPx = 500, heightPx = 700))
        // Dock hides on unpin -> viewport grows -> distance falls inside
        // the enter threshold (or at content end) without user intent:
        // an unpinned reader must stay unpinned.
        assertFalse(
            nextStickToBottom(
                prev = false, distancePx = 100, atContentEnd = false,
                hasItems = true, isLastItemVisible = true,
                stickEnterPx = 160, stickExitPx = 320,
                viewportGrew = true,
            ),
        )
        assertFalse(
            nextStickToBottom(
                prev = false, distancePx = -50, atContentEnd = true,
                hasItems = true, isLastItemVisible = true,
                stickEnterPx = 160, stickExitPx = 320,
                viewportGrew = true,
            ),
        )
        // Pinned stays pinned across growth.
        assertTrue(
            nextStickToBottom(
                prev = true, distancePx = 900, atContentEnd = false,
                hasItems = true, isLastItemVisible = true,
                stickEnterPx = 160, stickExitPx = 320,
                viewportGrew = true,
            ),
        )
        // Mid-drag growth emission (reviewer blocker): proximity and
        // at-content-end must not re-pin while the finger is active.
        assertFalse(
            nextStickToBottom(
                prev = false, distancePx = 100, atContentEnd = false,
                hasItems = true, isLastItemVisible = true, isScrollInProgress = true,
                stickEnterPx = 160, stickExitPx = 320,
                viewportGrew = true,
            ),
        )
        assertFalse(
            nextStickToBottom(
                prev = false, distancePx = -50, atContentEnd = true,
                hasItems = true, isLastItemVisible = true, isScrollInProgress = true,
                stickEnterPx = 160, stickExitPx = 320,
                viewportGrew = true,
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
    fun streamingTailHandlesCrAndCrlfLineEndings() {
        assertEquals("a\nb", streamingTailLines("a\r\nb"))
        assertEquals("a\nb", streamingTailLines("a\rb"))
        assertEquals("b\nc", streamingTailLines("a\r\nb\r\nc\r\n", maxLines = 2))
        assertEquals("", streamingTailLines("\r\n"))
        assertEquals("y\nz", streamingTailLines("x\ry\nz", maxLines = 2))
    }

    @Test
    fun streamingTailPreservesBlankLinesInTail() {
        assertEquals("\nb", streamingTailLines("a\n\nb", maxLines = 2))
        assertEquals("b", streamingTailLines("a\n\nb", maxLines = 1))
        assertEquals("\n", streamingTailLines("\n\n"))
    }

    @Test
    fun scrimPeakFadesInOverFadeZone() {
        // Continuous peak: 0 at the bottom, smoothstep ramp to 1 over
        // the 48dp fade zone, 1 beyond it, 0 without items/fade zone.
        assertEquals(0f, scrimPeakAlphaFor(distancePx = -40, fadePx = 48, hasItems = true), 0.001f)
        assertEquals(0f, scrimPeakAlphaFor(distancePx = 0, fadePx = 48, hasItems = true), 0.001f)
        assertEquals(0.5f, scrimPeakAlphaFor(distancePx = 24, fadePx = 48, hasItems = true), 0.001f)
        assertEquals(1f, scrimPeakAlphaFor(distancePx = 48, fadePx = 48, hasItems = true), 0.001f)
        assertEquals(1f, scrimPeakAlphaFor(distancePx = 400, fadePx = 48, hasItems = true), 0.001f)
        assertEquals(0f, scrimPeakAlphaFor(distancePx = 400, fadePx = 48, hasItems = false), 0.001f)
        assertEquals(0f, scrimPeakAlphaFor(distancePx = 400, fadePx = 0, hasItems = true), 0.001f)
    }

    @Test
    fun stickKeepsPinOnGrowthAndShrinkOnly() {
        // Append below the fold while pinned: keep pin (autoscroll follow).
        assertTrue(
            nextStickToBottom(
                prev = true, distancePx = 900, atContentEnd = false,
                hasItems = true, isLastItemVisible = false,
                contentGrew = true,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
        // Viewport shrink (dock/todo bar appears) while pinned: keep pin.
        assertTrue(
            nextStickToBottom(
                prev = true, distancePx = 900, atContentEnd = false,
                hasItems = true, isLastItemVisible = false,
                viewportShrank = true,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
        // Programmatic scroll in flight: keep previous state both ways.
        assertTrue(
            nextStickToBottom(
                prev = true, distancePx = 900, atContentEnd = false,
                hasItems = true, isLastItemVisible = true, isScrollInProgress = true,
                programmaticScroll = true,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
        assertFalse(
            nextStickToBottom(
                prev = false, distancePx = 900, atContentEnd = false,
                hasItems = true, isLastItemVisible = true, isScrollInProgress = true,
                programmaticScroll = true,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
        // Idle, unpinned, far from bottom: stays unpinned (no growth).
        assertFalse(
            nextStickToBottom(
                prev = false, distancePx = 900, atContentEnd = false,
                hasItems = true, isLastItemVisible = true,
                stickEnterPx = 160, stickExitPx = 320,
            ),
        )
    }

    @Test
    fun remainingScrollEstimateCombinesPartialAndUnseen() {
        // Bottom row fully inside viewport, nothing unseen (reverse
        // layout: bottomVisibleIndex 0 is the newest row).
        assertEquals(
            0f,
            remainingScrollEstimatePx(
                bottomVisibleIndex = 0, bottomVisibleSize = 100,
                bottomVisibleOffset = 900, viewportEndOffset = 1_000,
                avgVisibleSizePx = 100f,
            ),
            0.001f,
        )
        // Partial overflow 950+100-1000=50 plus 2 unseen below (indices
        // 0,1 under the fold) at avg 100.
        assertEquals(
            250f,
            remainingScrollEstimatePx(
                bottomVisibleIndex = 2, bottomVisibleSize = 100,
                bottomVisibleOffset = 950, viewportEndOffset = 1_000,
                avgVisibleSizePx = 100f,
            ),
            0.001f,
        )
        // Pure-core edge: bottomVisibleIndex -1 (wrapper returns 0f
        // before this when nothing is laid out) clamps both terms to 0.
        assertEquals(
            0f,
            remainingScrollEstimatePx(
                bottomVisibleIndex = -1, bottomVisibleSize = 0,
                bottomVisibleOffset = 0, viewportEndOffset = 1_000,
                avgVisibleSizePx = 100f,
            ),
            0.001f,
        )
    }
}
