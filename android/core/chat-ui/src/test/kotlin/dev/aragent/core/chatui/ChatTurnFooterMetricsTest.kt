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

    // ---- cache segment visibility: hidden at null/0, shown above 0 ----

    @Test
    fun visibleCacheReadHiddenAtNullAndZero() {
        assertNull(turnFooterVisibleCacheRead(summary(cacheRead = null)))
        assertNull(turnFooterVisibleCacheRead(summary(cacheRead = 0L)))
        assertNull(turnFooterVisibleCacheRead(summary(cacheRead = -1L)))
    }

    @Test
    fun visibleCacheReadPresentAboveZero() {
        assertEquals(1L, turnFooterVisibleCacheRead(summary(cacheRead = 1L)))
        assertEquals(2_048L, turnFooterVisibleCacheRead(summary(cacheRead = 2_048L)))
    }

    @Test
    fun collapsedKeysOmitCacheAtNullAndZero() {
        assertEquals(listOf("in", "out"), turnFooterCollapsedSegmentKeys(summary(cacheRead = null)))
        assertEquals(listOf("in", "out"), turnFooterCollapsedSegmentKeys(summary(cacheRead = 0L)))
    }

    @Test
    fun collapsedKeysIncludeCacheOnlyAboveZero() {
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
    fun collapsedKeysCacheIndependentOfTokensIn() {
        // Cache reads are their own usage signal: present even when the
        // in/out segments are unknown, mirroring the row construction.
        val keys = turnFooterCollapsedSegmentKeys(summary(cacheRead = 512L, tokensIn = null))
        assertTrue("cache" in keys)
        assertEquals(listOf("cache"), keys)
    }

    @Test
    fun collapsedKeysShowInOutWhenOnlyCacheWriteKnown() {
        // cacheWrite alone is a known prompt (OMP folds it into ↑):
        // in/out show; the cache segment still needs reads > 0.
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
        val keys = turnFooterCollapsedSegmentKeys(summary(cacheRead = 512L, hasAssistant = false))
        assertTrue(keys.isEmpty())
    }

    // ---- single-line long metrics: rate survives with cache hidden ----

    @Test
    fun collapsedKeysKeepRateWhenCacheHidden() {
        // Long metrics (large token counts + rate) stay one line of
        // segments: dropping `cache 0` must not drop or reorder the rate.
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
    fun collapsedKeysFullOrderWithCacheAndRate() {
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
    fun collapsedKeysMatchVisibleCacheRead() {
        val samples = listOf(
            summary(cacheRead = null),
            summary(cacheRead = 0L),
            summary(cacheRead = 7L),
            summary(cacheRead = 7L, tokensIn = null),
            summary(cacheRead = 7L, hasAssistant = false),
        )
        samples.forEach { sample ->
            val expectCache = sample.hasAssistant && turnFooterVisibleCacheRead(sample) != null
            assertEquals(
                "cache key mismatch for $sample",
                expectCache,
                "cache" in turnFooterCollapsedSegmentKeys(sample),
            )
        }
    }

    @Test
    fun detailKeysNeverDuplicateCache() {
        val sample = summary(cacheRead = 2_048L).copy(cost = 0.5, premiumRequests = 3L)
        val collapsed = turnFooterCollapsedSegmentKeys(sample)
        val detail = turnFooterDetailSegmentKeys(sample)
        assertEquals(1, collapsed.count { it == "cache" })
        assertTrue("cache" !in detail)
        assertTrue(collapsed.intersect(detail.toSet()).isEmpty())
    }
}
