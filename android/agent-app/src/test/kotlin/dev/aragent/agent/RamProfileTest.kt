package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Test

class RamProfileTest {

    @Test
    fun totalMemMbConversionTreatsUnknownAsZero() {
        assertEquals(0L, totalMemMbFromBytes(0L))
        assertEquals(0L, totalMemMbFromBytes(-1L))
        assertEquals(8192L, totalMemMbFromBytes(8L * 1024L * 1024L * 1024L))
    }
}
