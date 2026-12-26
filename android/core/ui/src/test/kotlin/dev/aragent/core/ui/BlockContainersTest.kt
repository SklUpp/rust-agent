package dev.aragent.core.ui

import androidx.compose.ui.Alignment
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class BlockContainersTest {

    @Test
    fun dimensExposeSharedBlockMaxHeightEverywhere() {
        assertEquals(280.dp, AragentDimens.Default.blockMaxHeight)
        assertEquals(280.dp, AragentDimensTokens.blockMaxHeight)
    }

    @Test
    fun stripeDimensExposeTranscriptAndPillPresets() {
        assertEquals(4.dp, AragentDimens.Default.stripeRailWidth)
        assertEquals(2.dp, AragentDimens.Default.stripeRailCornerRadius)
        assertEquals(3.dp, AragentDimens.Default.stripePillWidth)
        assertEquals(4.dp, AragentDimensTokens.stripeRailWidth)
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
    fun dividerCountJoinsAdjacentSlotsOnly() {
        assertEquals(0, blockDividerCount(-1))
        assertEquals(0, blockDividerCount(0))
        assertEquals(0, blockDividerCount(1))
        assertEquals(1, blockDividerCount(2))
        assertEquals(3, blockDividerCount(4))
    }

    @Test
    fun zeroHeightChildrenAreSkippedForDividers() {
        // Hidden middle child: visible siblings still get exactly one divider.
        assertEquals(listOf(0, 2), blockVisibleChildIndices(listOf(10, 0, 10)))
        assertEquals(1, blockDividerCountForHeights(listOf(10, 0, 10)))
        assertEquals(1, blockDividerCountForHeights(listOf(0, 10, 10)))
        assertEquals(1, blockDividerCountForHeights(listOf(10, 10, 0)))
        // All hidden or single visible: no divider, no phantom 1dp height.
        assertEquals(emptyList<Int>(), blockVisibleChildIndices(listOf(0, 0)))
        assertEquals(0, blockDividerCountForHeights(listOf(0, 0)))
        assertEquals(0, blockDividerCountForHeights(listOf(10, 0, 0)))
        assertEquals(0, blockDividerCountForHeights(emptyList()))
        // Negative heights (defensive) count as hidden too.
        assertEquals(listOf(1), blockVisibleChildIndices(listOf(-1, 10)))
    }

    @Test
    fun viewerPaddingReservesTouchTargetOnlyWithViewer() {
        assertEquals(48.dp, blockViewerEndPadding(hasViewer = true, touchTarget = 48.dp))
        assertEquals(0.dp, blockViewerEndPadding(hasViewer = false, touchTarget = 48.dp))
    }

    @Test
    fun viewerShowsOnlyWhenContentOverflowsOrTruncated() {
        // Short/single-line bodies: no viewer, no reserved end padding.
        assertFalse(blockViewerShouldShow(hasViewerAction = true, scrollMaxValue = 0))
        assertFalse(blockViewerShouldShow(hasViewerAction = false, scrollMaxValue = 0))
        // Overflowing body with an action: viewer shows.
        assertTrue(blockViewerShouldShow(hasViewerAction = true, scrollMaxValue = 1))
        assertTrue(blockViewerShouldShow(hasViewerAction = true, scrollMaxValue = 400))
        // Overflow alone never invents a viewer without an action.
        assertFalse(blockViewerShouldShow(hasViewerAction = false, scrollMaxValue = 400))
        // Explicit truncation shows even when the viewport fits.
        assertTrue(blockViewerShouldShow(hasViewerAction = true, scrollMaxValue = 0, truncated = true))
        assertFalse(blockViewerShouldShow(hasViewerAction = false, scrollMaxValue = 0, truncated = true))
    }

    @Test
    fun weightedHeightsSplitProportionallyWithLeftoverInOrder() {
        assertEquals(listOf(34, 33, 33), blockWeightedHeights(100, listOf(1f, 1f, 1f)))
        assertEquals(listOf(75, 25), blockWeightedHeights(100, listOf(3f, 1f)))
        assertEquals(listOf(0, 0), blockWeightedHeights(0, listOf(1f, 1f)))
        assertEquals(listOf(0, 0), blockWeightedHeights(100, listOf(0f, 0f)))
        assertEquals(emptyList<Int>(), blockWeightedHeights(100, emptyList()))
    }

    @Test
    fun weightedHeightsLeftoverSkipsZeroWeightEntries() {
        assertEquals(listOf(0, 50, 50), blockWeightedHeights(100, listOf(0f, 1f, 1f)))
        assertEquals(listOf(0, 51, 50), blockWeightedHeights(101, listOf(0f, 1f, 1f)))
        assertEquals(listOf(51, 0, 50), blockWeightedHeights(101, listOf(1f, 0f, 1f)))
    }

    @Test
    fun childXOffsetFollowsAlignmentLayoutDirectionAndCustomAlignments() {
        // LTR: Start flush left, End flush right, Center centered.
        assertEquals(0, blockChildXPx(Alignment.Start, 100, 40, LayoutDirection.Ltr))
        assertEquals(60, blockChildXPx(Alignment.End, 100, 40, LayoutDirection.Ltr))
        assertEquals(30, blockChildXPx(Alignment.CenterHorizontally, 100, 40, LayoutDirection.Ltr))
        // RTL: Start/End flip, Center unchanged.
        assertEquals(60, blockChildXPx(Alignment.Start, 100, 40, LayoutDirection.Rtl))
        assertEquals(0, blockChildXPx(Alignment.End, 100, 40, LayoutDirection.Rtl))
        assertEquals(30, blockChildXPx(Alignment.CenterHorizontally, 100, 40, LayoutDirection.Rtl))
        // Over-wide children clamp to 0 instead of placing negatively.
        assertEquals(0, blockChildXPx(Alignment.End, 40, 100, LayoutDirection.Ltr))
        assertEquals(0, blockChildXPx(Alignment.CenterHorizontally, 40, 100, LayoutDirection.Ltr))
        // Custom alignments are honored verbatim (and still clamped).
        val quarter = object : Alignment.Horizontal {
            override fun align(size: Int, space: Int, layoutDirection: LayoutDirection): Int =
                (space - size) / 4
        }
        assertEquals(15, blockChildXPx(quarter, 100, 40, LayoutDirection.Ltr))
        val negative = object : Alignment.Horizontal {
            override fun align(size: Int, space: Int, layoutDirection: LayoutDirection): Int = -5
        }
        assertEquals(0, blockChildXPx(negative, 100, 40, LayoutDirection.Ltr))
    }

    @Test
    fun gateAbsorbsLeftoverBelowThreshold() {
        val gate = ThresholdScrollGate(thresholdPx = 120f)
        assertEquals(-30f, gate.onPostScrollY(consumedY = -50f, availableY = -30f))
        assertEquals(-80f, gate.accumulatedPx)
    }

    @Test
    fun gatePassesLeftoverOnceThresholdCrossed() {
        val gate = ThresholdScrollGate(thresholdPx = 120f)
        gate.onPostScrollY(consumedY = -50f, availableY = -30f)
        assertEquals(0f, gate.onPostScrollY(consumedY = -30f, availableY = -30f))
        assertEquals(0f, gate.onPostScrollY(consumedY = -10f, availableY = -10f))
    }

    @Test
    fun gatePassesAtExactlyThreshold() {
        val gate = ThresholdScrollGate(thresholdPx = 120f)
        assertEquals(0f, gate.onPostScrollY(consumedY = -120f, availableY = -5f))
    }

    @Test
    fun gateRestartsAccumulationOnDirectionChange() {
        val gate = ThresholdScrollGate(thresholdPx = 120f)
        gate.onPostScrollY(consumedY = -100f, availableY = 0f)
        assertEquals(-100f, gate.accumulatedPx)
        assertEquals(10f, gate.onPostScrollY(consumedY = 10f, availableY = 10f))
        assertEquals(20f, gate.accumulatedPx)
    }

    @Test
    fun gateResetRestoresAbsorption() {
        val gate = ThresholdScrollGate(thresholdPx = 120f)
        gate.onPostScrollY(consumedY = -200f, availableY = -10f)
        assertEquals(0f, gate.onPostScrollY(consumedY = -10f, availableY = -10f))
        gate.reset()
        assertEquals(0f, gate.accumulatedPx)
        assertEquals(-10f, gate.onPostScrollY(consumedY = -10f, availableY = -10f))
    }

    @Test
    fun connectionIgnoresSideEffectDeltasAndResetsOnPostFling() = runBlocking {
        val gate = ThresholdScrollGate(thresholdPx = 120f)
        val connection = thresholdScrollConnectionFor(gate)
        val absorbed = connection.onPostScroll(
            Offset(0f, -50f), Offset(0f, -10f), NestedScrollSource.UserInput,
        )
        assertEquals(Offset(0f, -10f), absorbed)
        val fling = connection.onPostScroll(
            Offset(0f, -500f), Offset(0f, -500f), NestedScrollSource.SideEffect,
        )
        assertEquals(Offset.Zero, fling)
        assertEquals(-60f, gate.accumulatedPx)
        connection.onPostFling(
            androidx.compose.ui.unit.Velocity(0f, -100f),
            androidx.compose.ui.unit.Velocity(0f, -100f),
        )
        assertEquals(0f, gate.accumulatedPx)
    }

    @Test
    fun fadeEdgesTopOnlyAfterScrollingAwayFromStart() {
        assertEquals(false to true, scrollFadeEdges(scrollValuePx = 0, scrollMaxPx = 100))
        assertEquals(true to true, scrollFadeEdges(scrollValuePx = 50, scrollMaxPx = 100))
    }

    @Test
    fun fadeEdgesBottomOnlyWhileContentRemainsBelow() {
        assertEquals(true to false, scrollFadeEdges(scrollValuePx = 100, scrollMaxPx = 100))
    }

    @Test
    fun fadeEdgesNoneWhenContentDoesNotOverflow() {
        assertEquals(false to false, scrollFadeEdges(scrollValuePx = 0, scrollMaxPx = 0))
        assertEquals(false to false, scrollFadeEdges(scrollValuePx = 0, scrollMaxPx = -1))
    }
}
