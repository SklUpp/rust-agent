package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class FrameMetricsMonitorTest {

    @Test
    fun rejectsNonPositiveSentinelAndOverCapDurations() {
        assertFalse(isValidFrameDurationNs(0L))
        assertFalse(isValidFrameDurationNs(-1L))
        assertFalse(isValidFrameDurationNs(Long.MIN_VALUE))
        assertFalse(isValidFrameDurationNs(Long.MAX_VALUE))
        assertFalse(isValidFrameDurationNs(MAX_VALID_FRAME_DURATION_NS + 1L))
    }

    @Test
    fun acceptsPlausibleFrameDurations() {
        assertTrue(isValidFrameDurationNs(1L))
        assertTrue(isValidFrameDurationNs(16_666_667L))
        assertTrue(isValidFrameDurationNs(MAX_VALID_FRAME_DURATION_NS))
    }

    @Test
    fun invalidFramesDoNotMoveJankWindow() {
        val tracker = FrameJankTracker(budgetMs = 11.1)
        tracker.onFrame(Long.MAX_VALUE, nowMs = 1_000L)
        tracker.onFrame(-1L, nowMs = 1_000L)
        assertEquals(0, tracker.windowJankCount)
        assertEquals(0L, tracker.windowStartMs)

        tracker.onFrame(100_000_000L, nowMs = 1_000L)
        assertEquals(1, tracker.windowJankCount)

        tracker.onFrame(Long.MAX_VALUE, nowMs = 2_000L)
        assertEquals(1, tracker.windowJankCount)
        assertEquals(1_000L, tracker.windowStartMs)
    }

    @Test
    fun invalidFrameAfterWindowElapsedDoesNotRollUpWindow() {
        // Rejection must precede rollup too: an invalid frame arriving
        // after the 5s window elapsed must not reset the window.
        val tracker = FrameJankTracker(budgetMs = 11.1)
        tracker.onFrame(100_000_000L, nowMs = 1_000L)
        assertEquals(1, tracker.windowJankCount)

        tracker.onFrame(Long.MAX_VALUE, nowMs = 7_000L)
        assertEquals(1, tracker.windowJankCount)
        assertEquals(1_000L, tracker.windowStartMs)
    }
}
