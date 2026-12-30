package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class JumpPredicateTest {

    @Test
    fun hiddenWhilePinned() {
        assertFalse(
            shouldShowJumpToLatest(
                followState = FollowState.PINNED_FOLLOW,
                distanceFromEndPx = 500f,
                thresholdPx = 120f,
                totalItemsCount = 5,
            ),
        )
    }

    @Test
    fun shownBeyondThresholdWhileInspecting() {
        assertTrue(
            shouldShowJumpToLatest(
                followState = FollowState.USER_INSPECTING,
                distanceFromEndPx = 121f,
                thresholdPx = 120f,
                totalItemsCount = 5,
            ),
        )
        assertFalse(
            shouldShowJumpToLatest(
                followState = FollowState.USER_INSPECTING,
                distanceFromEndPx = 120f,
                thresholdPx = 120f,
                totalItemsCount = 5,
            ),
        )
        assertFalse(
            shouldShowJumpToLatest(
                followState = FollowState.USER_INSPECTING,
                distanceFromEndPx = 119f,
                thresholdPx = 120f,
                totalItemsCount = 5,
            ),
        )
    }

    @Test
    fun shownWhileInteractingAwayFromEnd() {
        assertTrue(
            shouldShowJumpToLatest(
                followState = FollowState.USER_INTERACTING,
                distanceFromEndPx = 400f,
                thresholdPx = 120f,
                totalItemsCount = 3,
            ),
        )
    }

    @Test
    fun hiddenWithoutViewportThreshold() {
        assertFalse(
            shouldShowJumpToLatest(
                followState = FollowState.USER_INSPECTING,
                distanceFromEndPx = 500f,
                thresholdPx = 0f,
                totalItemsCount = 3,
            ),
        )
    }

    @Test
    fun hiddenForEmptyList() {
        assertFalse(
            shouldShowJumpToLatest(
                followState = FollowState.USER_INSPECTING,
                distanceFromEndPx = 500f,
                thresholdPx = 120f,
                totalItemsCount = 0,
            ),
        )
    }

    @Test
    fun heldSteadyWhileScrolling() {
        // Mid-fling frames keep the previous state instead of flapping
        // on the threshold crossing.
        assertTrue(
            shouldShowJumpToLatest(
                followState = FollowState.USER_INSPECTING,
                distanceFromEndPx = 10f,
                thresholdPx = 120f,
                totalItemsCount = 5,
                isScrollInProgress = true,
                previouslyShown = true,
            ),
        )
        assertFalse(
            shouldShowJumpToLatest(
                followState = FollowState.USER_INSPECTING,
                distanceFromEndPx = 900f,
                thresholdPx = 120f,
                totalItemsCount = 5,
                isScrollInProgress = true,
                previouslyShown = false,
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
    fun distanceFromEndMeasuresBottomEdgePastViewportPlusUnseen() {
        // Content end at the viewport end: zero distance.
        assertEquals(
            0f,
            distanceFromEndPx(
                viewportEndOffset = 1_000,
                lastVisibleBottomPx = 900,
                unseenBelowHeightPx = 0f,
            ),
            0.001f,
        )
        // Partially visible last row overflow.
        assertEquals(
            50f,
            distanceFromEndPx(
                viewportEndOffset = 1_000,
                lastVisibleBottomPx = 1_050,
                unseenBelowHeightPx = 0f,
            ),
            0.001f,
        )
        // Unseen rows after the last visible one.
        assertEquals(
            250f,
            distanceFromEndPx(
                viewportEndOffset = 1_000,
                lastVisibleBottomPx = 900,
                unseenBelowHeightPx = 250f,
            ),
            0.001f,
        )
        // Partial overflow plus unseen rows combine.
        assertEquals(
            150f,
            distanceFromEndPx(
                viewportEndOffset = 1_000,
                lastVisibleBottomPx = 1_100,
                unseenBelowHeightPx = 50f,
            ),
            0.001f,
        )
    }

    @Test
    fun remainingScrollEstimateCombinesPartialAndUnseen() {
        // Forward layout: last visible row fully inside the viewport,
        // nothing after it (index 1 of 2 total).
        assertEquals(
            0f,
            remainingScrollEstimatePx(
                lastVisibleIndex = 1, lastVisibleSize = 100,
                lastVisibleOffset = 900, viewportEndOffset = 1_000,
                totalItemsCount = 2, avgVisibleSizePx = 100f,
            ),
            0.001f,
        )
        // Partial overflow 950+100-1000=50 plus 2 unseen rows after
        // index 2 at avg 100.
        assertEquals(
            250f,
            remainingScrollEstimatePx(
                lastVisibleIndex = 2, lastVisibleSize = 100,
                lastVisibleOffset = 950, viewportEndOffset = 1_000,
                totalItemsCount = 5, avgVisibleSizePx = 100f,
            ),
            0.001f,
        )
        // Pure-core edge: no visible row (index -1) returns 0 before
        // both terms apply.
        assertEquals(
            0f,
            remainingScrollEstimatePx(
                lastVisibleIndex = -1, lastVisibleSize = 0,
                lastVisibleOffset = 0, viewportEndOffset = 1_000,
                totalItemsCount = 5, avgVisibleSizePx = 100f,
            ),
            0.001f,
        )
    }

    @Test
    fun scrollDownFabVisibleOnlyBeyondThresholdPxFromBottom() {
        // Threshold arrives in px: the call site converts the 240dp
        // constant via density (AgentChatScreen); this pins the constant
        // value and the strict-greater-than predicate only.
        val threshold = JUMP_TO_LATEST_THRESHOLD_DP.toFloat()
        assertEquals(240f, threshold, 0.001f)
        assertFalse(
            shouldShowJumpToLatest(
                followState = FollowState.USER_INSPECTING,
                distanceFromEndPx = threshold,
                thresholdPx = threshold,
                totalItemsCount = 5,
            ),
        )
        assertTrue(
            shouldShowJumpToLatest(
                followState = FollowState.USER_INSPECTING,
                distanceFromEndPx = threshold + 1f,
                thresholdPx = threshold,
                totalItemsCount = 5,
            ),
        )
    }

    @Test
    fun effectiveFabThresholdUsesOneViewportWhenShorterThan240dp() {
        assertEquals(240f, scrollFabThresholdPx(240f, 800f), 0.001f)
        assertEquals(200f, scrollFabThresholdPx(240f, 200f), 0.001f)
        assertEquals(240f, scrollFabThresholdPx(240f, 0f), 0.001f)
        // Shorter viewport: the FAB shows past one full screen.
        val threshold = scrollFabThresholdPx(240f, 200f)
        assertFalse(
            shouldShowJumpToLatest(
                followState = FollowState.USER_INSPECTING,
                distanceFromEndPx = 200f,
                thresholdPx = threshold,
                totalItemsCount = 5,
            ),
        )
        assertTrue(
            shouldShowJumpToLatest(
                followState = FollowState.USER_INSPECTING,
                distanceFromEndPx = 201f,
                thresholdPx = threshold,
                totalItemsCount = 5,
            ),
        )
    }
}
