package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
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

    // ---- cache segment: never on the turn footer (OMP parity) ----

    @Test
    fun collapsedKeysOmitCacheAtNullAndZero() {
        assertEquals(listOf("in", "out"), turnFooterCollapsedSegmentKeys(summary(cacheRead = null)))
        assertEquals(listOf("in", "out"), turnFooterCollapsedSegmentKeys(summary(cacheRead = 0L)))
    }

    @Test
    fun collapsedKeysNeverIncludeCache() {
        assertEquals(
            listOf("in", "out"),
            turnFooterCollapsedSegmentKeys(summary(cacheRead = 2_048L)),
        )
        assertEquals(
            listOf("in", "out"),
            turnFooterCollapsedSegmentKeys(summary(cacheRead = 1L)),
        )
    }

    @Test
    fun collapsedKeysCacheReadAloneShowsNoSegments() {
        // Turn footer never carries cache reads (OMP TurnUsageSummary):
        // with prompt unknown there are no collapsed segments at all.
        val keys = turnFooterCollapsedSegmentKeys(summary(cacheRead = 512L, tokensIn = null))
        assertEquals(emptyList<String>(), keys)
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
            listOf("in", "out"),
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
    fun collapsedKeysFullOrderWithRate() {
        val keys = turnFooterCollapsedSegmentKeys(
            summary(
                cacheRead = 300_000L,
                tokensIn = 1_200_000L,
                tokensOut = 850_000L,
                requestDurationMs = 5_000L,
            ),
        )
        assertEquals(listOf("in", "out", "rate"), keys)
    }

    @Test
    fun collapsedKeysNeverContainCache() {
        val samples = listOf(
            summary(cacheRead = null),
            summary(cacheRead = 0L),
            summary(cacheRead = 7L),
            summary(cacheRead = 7L, tokensIn = null),
            summary(cacheRead = 7L, hasAssistant = false),
        )
        samples.forEach { sample ->
            assertTrue(
                "cache key present for $sample",
                "cache" !in turnFooterCollapsedSegmentKeys(sample),
            )
        }
    }

    @Test
    fun detailKeysNeverContainCache() {
        val sample = summary(cacheRead = 2_048L).copy(cost = 0.5, premiumRequests = 3L)
        val collapsed = turnFooterCollapsedSegmentKeys(sample)
        val detail = turnFooterDetailSegmentKeys(sample)
        assertEquals(0, collapsed.count { it == "cache" })
        assertTrue("cache" !in detail)
        assertTrue(collapsed.intersect(detail.toSet()).isEmpty())
    }
}
