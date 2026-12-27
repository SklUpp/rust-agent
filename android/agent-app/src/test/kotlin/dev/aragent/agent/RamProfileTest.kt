package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class RamProfileTest {

    @Test
    fun eightGiBIsTheHighProfileBoundary() {
        assertFalse(isHighRamProfile(0L))
        assertFalse(isHighRamProfile(4L * 1024L * 1024L * 1024L))
        assertFalse(isHighRamProfile(HIGH_RAM_THRESHOLD_BYTES - 1L))
        assertTrue(isHighRamProfile(HIGH_RAM_THRESHOLD_BYTES))
        assertTrue(isHighRamProfile(16L * 1024L * 1024L * 1024L))
    }

    @Test
    fun totalMemMbConversionTreatsUnknownAsZero() {
        assertEquals(0L, totalMemMbFromBytes(0L))
        assertEquals(0L, totalMemMbFromBytes(-1L))
        assertEquals(8192L, totalMemMbFromBytes(HIGH_RAM_THRESHOLD_BYTES))
    }
}
