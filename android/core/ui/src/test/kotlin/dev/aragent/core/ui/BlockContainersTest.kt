package dev.aragent.core.ui

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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
    fun viewerBadgeIs14IconIn26BadgeInside48TouchTarget() {
        assertEquals(14.dp, AragentDimensTokens.iconSm)
        assertEquals(6.dp, BlockViewerBadgePadding)
        val badge = blockViewerBadgeSize(AragentDimensTokens.iconSm, BlockViewerBadgePadding)
        assertEquals(26.dp, badge)
        assertEquals(48.dp, AragentDimensTokens.touchTarget)
        assertTrue(badge < AragentDimensTokens.touchTarget)
    }

    @Test
    fun previewHeightUsesTwelveLinesThenFallbacks() {
        assertEquals(12 * 20f * 1f, blockPreviewHeightDp(20f, 14f, 1f).value, 0.001f)
        assertEquals(12 * 20f * 1.25f, blockPreviewHeightDp(20f, 14f, 1.25f).value, 0.001f)
        assertEquals(12 * 14f * 1.35f, blockPreviewHeightDp(0f, 14f, 1f).value, 0.001f)
        assertEquals(180.dp, blockPreviewHeightDp(0f, 0f, 1f))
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
        // Forced viewer (read cards) shows even for a short body.
        assertTrue(blockViewerShouldShow(hasViewerAction = true, scrollMaxValue = 0, forceShow = true))
        assertFalse(blockViewerShouldShow(hasViewerAction = false, scrollMaxValue = 0, forceShow = true))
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
