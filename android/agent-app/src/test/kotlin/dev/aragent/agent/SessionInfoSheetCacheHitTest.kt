package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SessionInfoSheetCacheHitTest {

    @Test
    fun cacheHitRatePercentDividesCacheReadsByPromptTotal() {
        assertEquals(25, cacheHitRatePercent(UiSessionStats(tokensIn = 300L, cacheReadTokens = 100L)))
        assertEquals(100, cacheHitRatePercent(UiSessionStats(tokensIn = 0L, cacheReadTokens = 50L)))
        assertEquals(0, cacheHitRatePercent(UiSessionStats(tokensIn = 50L)))
        assertNull(cacheHitRatePercent(UiSessionStats()))
        assertNull(cacheHitRatePercent(UiSessionStats(cacheReadTokens = 0L)))
    }
}
