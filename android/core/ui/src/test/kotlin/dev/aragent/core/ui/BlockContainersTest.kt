package dev.aragent.core.ui

import androidx.compose.foundation.ScrollState
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class BlockContainersTest {

    @Test
    fun dimensExposeSharedBlockMaxHeightEverywhere() {
        assertEquals(300.dp, AragentDimens.Default.blockMaxHeight)
        assertEquals(300.dp, AragentDimensTokens.blockMaxHeight)
    }

    @Test
    fun outputShapeRoundsAllFourCornersAt8dp() {
        assertEquals(androidx.compose.foundation.shape.RoundedCornerShape(6.dp), BlockOutputShape)
        assertEquals(androidx.compose.foundation.shape.CornerSize(6.dp), BlockOutputShape.topStart)
        assertEquals(androidx.compose.foundation.shape.CornerSize(6.dp), BlockOutputShape.topEnd)
        assertEquals(androidx.compose.foundation.shape.CornerSize(6.dp), BlockOutputShape.bottomStart)
        assertEquals(androidx.compose.foundation.shape.CornerSize(6.dp), BlockOutputShape.bottomEnd)
    }

    @Test
    fun monoLabelIsCompactOutputSize() {
        assertEquals(12.sp, AragentMono.label.fontSize)
        assertEquals(16.5.sp, AragentMono.label.lineHeight)
    }

    @Test
    fun stripeDimensExposeTranscriptAndPillPresets() {
        assertEquals(3.dp, AragentDimens.Default.stripeRailWidth)
        assertEquals(2.dp, AragentDimens.Default.stripeRailCornerRadius)
        assertEquals(3.dp, AragentDimens.Default.stripePillWidth)
        assertEquals(3.dp, AragentDimensTokens.stripeRailWidth)
        assertEquals(2.dp, AragentDimensTokens.stripeRailCornerRadius)
        assertEquals(3.dp, AragentDimensTokens.stripePillWidth)
    }

    @Test
    fun stripeRailXUsesStartEdgeInLtrAndEndEdgeInRtl() {
        // Transcript preset width.
        assertEquals(0f, stripeRailXPx(100f, 8f, LayoutDirection.Ltr), 0f)
        assertEquals(92f, stripeRailXPx(100f, 8f, LayoutDirection.Rtl), 0f)
        // Pill preset width takes the same start-edge math.
        assertEquals(0f, stripeRailXPx(100f, 3f, LayoutDirection.Ltr), 0f)
        assertEquals(97f, stripeRailXPx(100f, 3f, LayoutDirection.Rtl), 0f)
    }

    @Test
    fun stripeRailWidthClampsToContainerAndNeverNegative() {
        assertEquals(8f, stripeRailWidthPx(100f, 8f), 0f)
        assertEquals(4f, stripeRailWidthPx(4f, 8f), 0f)
        assertEquals(0f, stripeRailXPx(4f, 8f, LayoutDirection.Rtl), 0f)
        assertEquals(0f, stripeRailWidthPx(100f, -8f), 0f)
        assertEquals(0f, stripeRailWidthPx(-100f, 8f), 0f)
        assertEquals(0f, stripeRailXPx(-100f, 8f, LayoutDirection.Rtl), 0f)
    }

    @Test
    fun onlyOutputRoleUsesContainerFill() {
        assertFalse(blockRoleUsesContainerFill(BlockRole.Input))
        assertTrue(blockRoleUsesContainerFill(BlockRole.Output))
        assertFalse(blockRoleUsesContainerFill(BlockRole.Error))
        assertFalse(blockRoleUsesContainerFill(BlockRole.Meta))
    }

    @Test
    fun boundedScrollConsumptionHoldsOnlyBetweenMinAndMax() {
        // Mid-scroll, leftover in either direction stays with the inner body.
        assertEquals(-10f, boundedScrollConsumption(-10f, scrollValue = 50, scrollMaxValue = 100), 0f)
        assertEquals(10f, boundedScrollConsumption(10f, scrollValue = 50, scrollMaxValue = 100), 0f)
        assertEquals(0f, boundedScrollConsumption(0f, scrollValue = 50, scrollMaxValue = 100), 0f)
    }

    @Test
    fun boundedScrollConsumptionHandsOffAtBoundaries() {
        // At the start, a downward drag (positive leftover) goes to the parent.
        assertEquals(0f, boundedScrollConsumption(25f, scrollValue = 0, scrollMaxValue = 100), 0f)
        // At the end, an upward drag (negative leftover) goes to the parent.
        assertEquals(0f, boundedScrollConsumption(-25f, scrollValue = 100, scrollMaxValue = 100), 0f)
        // No overflow: both directions hand off.
        assertEquals(0f, boundedScrollConsumption(25f, scrollValue = 0, scrollMaxValue = 0), 0f)
        assertEquals(0f, boundedScrollConsumption(-25f, scrollValue = 0, scrollMaxValue = 0), 0f)
    }

    @Test
    fun boundaryConnectionHoldsWithinBoundsAndHandsOffAtEdge() {
        // Value 50 has room back toward the start (positive leftover held);
        // boundary decisions delegate to boundedScrollConsumption (pinned
        // above). Before first layout maxValue is Int.MAX_VALUE, so the
        // at-end hand-off cannot be constructed via ScrollState here; the
        // start boundary (value 0) can. SideEffect flings pass through.
        val state = ScrollState(initial = 50)
        val connection = boundaryScrollConnectionFor(state)
        val held = connection.onPostScroll(
            Offset(0f, 10f), Offset(0f, 10f), NestedScrollSource.UserInput,
        )
        assertEquals(Offset(0f, 10f), held)
        val atStart = boundaryScrollConnectionFor(ScrollState(initial = 0))
        val handedOff = atStart.onPostScroll(
            Offset(0f, 10f), Offset(0f, 10f), NestedScrollSource.UserInput,
        )
        assertEquals(Offset.Zero, handedOff)
        val fling = connection.onPostScroll(
            Offset(0f, -500f), Offset(0f, -500f), NestedScrollSource.SideEffect,
        )
        assertEquals(Offset.Zero, fling)
    }

    @Test
    fun boundaryConnectionPassesFlingThroughUnconsumed() {
        // Flings are never consumed by the boundary connection: the
        // inner scroll handles its own fling, leftovers go to the parent.
        val connection = boundaryScrollConnectionFor(ScrollState(initial = 50))
        runBlocking {
            assertEquals(Velocity.Zero, connection.onPreFling(Velocity(0f, -1200f)))
            assertEquals(
                Velocity.Zero,
                connection.onPostFling(Velocity(0f, -1200f), Velocity(0f, -1200f)),
            )
        }
    }

    @Test
    fun fadeEdgesTopOnlyAfterScrollingAwayFromStart() {
        assertEquals(false to true, scrollFadeEdges(scrollValuePx = 0, scrollMaxPx = 100))
        assertEquals(true to true, scrollFadeEdges(scrollValuePx = 50, scrollMaxPx = 100))
    }

    @Test
    fun fadeEdgesNoneAtEndOrWithoutOverflow() {
        // canScrollForward is false at the end: no gradient hides the tail.
        assertEquals(false to false, scrollFadeEdges(scrollValuePx = 100, scrollMaxPx = 100))
        assertEquals(false to false, scrollFadeEdges(scrollValuePx = 0, scrollMaxPx = 0))
        assertEquals(false to false, scrollFadeEdges(scrollValuePx = 0, scrollMaxPx = -1))
    }

    @Test
    fun tailFollowPinsBottomOnGrowthWhileTracking() {
        val state = TailFollowState()
        // First overflow: initial jump runs once, then growth pins to tail.
        assertEquals(
            100,
            state.onFrame(
                value = 0, maxValue = 100,
                isScrollInProgress = false, tracking = true, initialScrollToBottom = true,
            ),
        )
        assertTrue(state.initialPositionApplied)
        assertEquals(
            140,
            state.onFrame(
                value = 100, maxValue = 140,
                isScrollInProgress = false, tracking = true, initialScrollToBottom = true,
            ),
        )
        // No growth: no jump.
        assertNull(
            state.onFrame(
                value = 140, maxValue = 140,
                isScrollInProgress = false, tracking = true, initialScrollToBottom = true,
            ),
        )
    }

    @Test
    fun tailFollowYieldsToUserScrollBackUntilReturnedToEnd() {
        val state = TailFollowState()
        state.onFrame(
            value = 0, maxValue = 100,
            isScrollInProgress = false, tracking = true, initialScrollToBottom = true,
        )
        // Drag session starts without moving yet.
        assertNull(
            state.onFrame(
                value = 100, maxValue = 100,
                isScrollInProgress = true, tracking = true, initialScrollToBottom = true,
            ),
        )
        // User drags back up: following suspends, so streaming growth does
        // not yank the viewport down.
        assertNull(
            state.onFrame(
                value = 40, maxValue = 100,
                isScrollInProgress = true, tracking = true, initialScrollToBottom = true,
            ),
        )
        assertFalse(state.following)
        assertNull(
            state.onFrame(
                value = 40, maxValue = 160,
                isScrollInProgress = false, tracking = true, initialScrollToBottom = true,
            ),
        )
        // Scrolling back to the end re-enables following.
        assertNull(
            state.onFrame(
                value = 160, maxValue = 160,
                isScrollInProgress = true, tracking = true, initialScrollToBottom = true,
            ),
        )
        assertTrue(state.following)
        assertEquals(
            200,
            state.onFrame(
                value = 160, maxValue = 200,
                isScrollInProgress = false, tracking = true, initialScrollToBottom = true,
            ),
        )
    }

    @Test
    fun tailFollowAtEndWinsOverScrollBackWhenContentShrinks() {
        // Content shrank during an active scroll: ScrollState clamps the
        // value to the new end, so at-end and value<last both hold. The
        // user never scrolled back — following must stay on.
        val state = TailFollowState()
        assertEquals(
            100,
            state.onFrame(
                value = 0, maxValue = 100,
                isScrollInProgress = false, tracking = true, initialScrollToBottom = true,
            ),
        )
        assertNull(
            state.onFrame(
                value = 100, maxValue = 100,
                isScrollInProgress = true, tracking = true, initialScrollToBottom = true,
            ),
        )
        assertNull(
            state.onFrame(
                value = 60, maxValue = 60,
                isScrollInProgress = true, tracking = true, initialScrollToBottom = true,
            ),
        )
        assertTrue(state.following)
        assertEquals(
            90,
            state.onFrame(
                value = 60, maxValue = 90,
                isScrollInProgress = false, tracking = true, initialScrollToBottom = true,
            ),
        )
    }

    @Test
    fun tailFollowDoesNothingWhenNotTracking() {
        val state = TailFollowState()
        assertNull(
            state.onFrame(
                value = 0, maxValue = 100,
                isScrollInProgress = false, tracking = false, initialScrollToBottom = false,
            ),
        )
        assertNull(
            state.onFrame(
                value = 50, maxValue = 100,
                isScrollInProgress = true, tracking = false, initialScrollToBottom = false,
            ),
        )
    }
}
