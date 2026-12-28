package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatTurnFooterMetricsTest {

    private fun summary(
        cacheRead: Long? = null,
        tokensIn: Long? = 100L,
        tokensOut: Long? = 50L,
        requestDurationMs: Long? = null,
        cacheWrite: Long? = null,
        hasAssistant: Boolean = true,
    ) = ChatTurnSummary(
        hasAssistant = hasAssistant,
        tokensIn = tokensIn,
        tokensOut = tokensOut,
        cacheRead = cacheRead,
        cacheWrite = cacheWrite,
        requestDurationMs = requestDurationMs,
    )

    // ---- cache segment: backend value, no local summing ----

    @Test
    fun collapsedKeysOmitCacheAtNullAndZero() {
        assertEquals(listOf("in", "out"), turnFooterCollapsedSegmentKeys(summary(cacheRead = null)))
        assertEquals(listOf("in", "out"), turnFooterCollapsedSegmentKeys(summary(cacheRead = 0L)))
        assertNull(turnFooterCacheRead(summary(cacheRead = null)))
        assertNull(turnFooterCacheRead(summary(cacheRead = 0L)))
        assertNull(turnFooterCacheRead(summary(cacheRead = -5L)))
    }

    @Test
    fun collapsedKeysIncludeCacheWhenPositive() {
        assertEquals(
            listOf("in", "out", "cache"),
            turnFooterCollapsedSegmentKeys(summary(cacheRead = 2_048L)),
        )
        assertEquals(
            listOf("in", "out", "cache"),
            turnFooterCollapsedSegmentKeys(summary(cacheRead = 1L)),
        )
    }

    @Test
    fun cacheValueIsBackendSummaryValueVerbatim() {
        assertEquals(2_048L, turnFooterCacheRead(summary(cacheRead = 2_048L)))
        assertEquals(1L, turnFooterCacheRead(summary(cacheRead = 1L)))
        // Prompt/cacheWrite never fold into the cache value.
        assertEquals(
            512L,
            turnFooterCacheRead(summary(cacheRead = 512L, tokensIn = 9_999L, cacheWrite = 777L)),
        )
    }

    @Test
    fun collapsedKeysCacheReadAloneShowsCacheSegment() {
        val keys = turnFooterCollapsedSegmentKeys(summary(cacheRead = 512L, tokensIn = null))
        assertEquals(listOf("cache"), keys)
    }

    @Test
    fun collapsedKeysShowInOutWhenOnlyCacheWriteKnown() {
        // cacheWrite alone is a known prompt (OMP folds it into ↑):
        // in/out show; cache joins only when cacheRead > 0.
        assertEquals(
            listOf("in", "out"),
            turnFooterCollapsedSegmentKeys(summary(tokensIn = null, cacheWrite = 25L)),
        )
        assertEquals(
            listOf("in", "out", "cache"),
            turnFooterCollapsedSegmentKeys(
                summary(tokensIn = null, cacheWrite = 25L, cacheRead = 512L),
            ),
        )
    }

    @Test
    fun collapsedKeysOmitInOutWhenPromptUnknown() {
        assertEquals(
            emptyList<String>(),
            turnFooterCollapsedSegmentKeys(summary(tokensIn = null, cacheWrite = null)),
        )
    }

    @Test
    fun collapsedKeysEmptyWithoutAssistantEvenWithCache() {
        // Package 6 (owner): no hasAssistant gate — token+cache show.
        val keys = turnFooterCollapsedSegmentKeys(summary(cacheRead = 512L, hasAssistant = false))
        assertEquals(listOf("in", "out", "cache"), keys)
    }

    // ---- single-line long metrics: cache sits between ↓ and rate ----

    @Test
    fun collapsedKeysKeepRateWithCacheZero() {
        val keys = turnFooterCollapsedSegmentKeys(
            summary(
                cacheRead = 0L,
                tokensIn = 1_200_000L,
                tokensOut = 850_000L,
                requestDurationMs = 5_000L,
            ),
        )
        assertEquals(listOf("in", "out", "rate"), keys)
    }

    @Test
    fun collapsedKeysFullOrderWithRateAndCache() {
        val keys = turnFooterCollapsedSegmentKeys(
            summary(
                cacheRead = 300_000L,
                tokensIn = 1_200_000L,
                tokensOut = 850_000L,
                requestDurationMs = 5_000L,
            ),
        )
        assertEquals(listOf("in", "out", "cache", "rate"), keys)
    }

    @Test
    fun detailKeysNeverContainCache() {
        val sample = summary(cacheRead = 2_048L).copy(cost = 0.5, premiumRequests = 3L)
        val collapsed = turnFooterCollapsedSegmentKeys(sample)
        val detail = turnFooterDetailSegmentKeys(sample)
        assertEquals(1, collapsed.count { it == "cache" })
        assertTrue("cache" !in detail)
        assertTrue(collapsed.intersect(detail.toSet()).isEmpty())
    }
}
