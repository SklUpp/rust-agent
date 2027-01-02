package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SessionInfoSheetCacheHitTest {

    @Test
    fun cacheHitRatePercentUsesOnlyLastRequestInputAndCacheRead() {
        assertEquals(
            25,
            cacheHitRatePercent(
                UiSessionStats(
                    tokensIn = 300L,
                    lastRequestTokensIn = 300L,
                    cacheReadTokens = 100L,
                ),
            ),
        )
        assertEquals(
            100,
            cacheHitRatePercent(
                UiSessionStats(
                    tokensIn = 0L,
                    lastRequestTokensIn = 0L,
                    cacheReadTokens = 50L,
                ),
            ),
        )
        assertEquals(
            0,
            cacheHitRatePercent(
                UiSessionStats(tokensIn = 50L, lastRequestTokensIn = 50L),
            ),
        )
        assertNull(cacheHitRatePercent(UiSessionStats(tokensIn = 300L, cacheReadTokens = 100L)))
        assertNull(cacheHitRatePercent(UiSessionStats()))
        assertNull(
            cacheHitRatePercent(
                UiSessionStats(lastRequestTokensIn = 0L, cacheReadTokens = 0L),
            ),
        )
    }
}
