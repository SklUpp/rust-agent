package dev.aragent.agent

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
}
