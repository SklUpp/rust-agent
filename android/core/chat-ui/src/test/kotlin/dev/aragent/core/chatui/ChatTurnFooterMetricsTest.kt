package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ChatTurnFooterMetricsTest {

    private fun summary(
        cacheRead: Long? = null,
        tokensIn: Long? = 100L,
        tokensOut: Long? = 50L,
        requestDurationMs: Long? = null,
        hasAssistant: Boolean = true,
    ) = ChatTurnSummary(
        hasAssistant = hasAssistant,
        tokensIn = tokensIn,
        tokensOut = tokensOut,
        cacheRead = cacheRead,
        requestDurationMs = requestDurationMs,
    )

    // ---- plan 2.1 left side: time only, never an outcome badge ----

    @Test
    fun timeLabelIsTimeOnlyForEveryOutcome() {
        val fixedTime: (Long?) -> String? = { "14:39:28" }
        ChatTurnOutcome.values().forEach { outcome ->
            val summary = summary().copy(
                startedAt = 1_000L,
                finishedAt = 2_000L,
                outcome = outcome,
            )
            assertEquals("14:39:28", turnFooterTimeLabel(summary, fixedTime))
        }
    }

    @Test
    fun shownTimestampPicksFinishForCompletedElseStart() {
        val completed = summary().copy(
            startedAt = 1_000L,
            finishedAt = 2_000L,
            outcome = ChatTurnOutcome.Completed,
        )
        assertEquals(2_000L, turnFooterShownTimestamp(completed))
        assertEquals(2_000L, turnFooterShownTimestamp(completed.copy(finishedAt = null)))
        listOf(ChatTurnOutcome.Cancelled, ChatTurnOutcome.Interrupted, ChatTurnOutcome.Failed).forEach {
            val nonCompleted = completed.copy(outcome = it)
            assertEquals(1_000L, turnFooterShownTimestamp(nonCompleted))
            assertEquals(1_000L, turnFooterShownTimestamp(nonCompleted.copy(startedAt = null)))
        }
    }

    // ---- plan 2.1 right side: visible separators and cache word ----

    @Test
    fun footerItemsInsertVisibleSeparatorsBetweenAdjacentSegments() {
        assertEquals("·", TURN_FOOTER_SEGMENT_SEPARATOR)
        assertEquals(
            listOf("in", "·", "out", "·", "cache", "·", "speed"),
            turnFooterItems(listOf("in", "out", "cache", "speed")),
        )
        assertEquals(listOf("cache"), turnFooterItems(listOf("cache")))
        assertEquals(emptyList<String>(), turnFooterItems(emptyList()))
    }

    @Test
    fun separatorsCollapseWithHiddenSpeedSegment() {
        val keys = listOf("in", "out", "cache", "speed")
        val widths = mapOf("in" to 40, "out" to 50, "cache" to 90, "speed" to 70)
        val visible = selectTurnFooterSegmentKeys(keys, widths, 270, 10)
        assertEquals(
            listOf("in", "·", "out", "·", "cache"),
            turnFooterItems(visible),
        )
    }

    @Test
    fun cacheSegmentTextShowsVisibleCacheWordAndValue() {
        assertEquals("cache 2.0K", turnFooterCacheText("cache %1\$s", "2.0K"))
        assertEquals("кэш 2.0K", turnFooterCacheText("кэш %1\$s", "2.0K"))
    }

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
        // Prompt tokens never fold into the cache value.
        assertEquals(
            512L,
            turnFooterCacheRead(summary(cacheRead = 512L, tokensIn = 9_999L)),
        )
    }

    @Test
    fun collapsedKeysCacheReadAloneShowsCacheSegment() {
        val keys = turnFooterCollapsedSegmentKeys(summary(cacheRead = 512L, tokensIn = null))
        assertEquals(listOf("cache"), keys)
    }

    @Test
    fun collapsedKeysOmitInOutWhenPromptUnknown() {
        assertEquals(
            emptyList<String>(),
            turnFooterCollapsedSegmentKeys(summary(tokensIn = null)),
        )
    }

    @Test
    fun collapsedKeysEmptyWithoutAssistantEvenWithCache() {
        // Package 6 (owner): no hasAssistant gate — token+cache show.
        val keys = turnFooterCollapsedSegmentKeys(summary(cacheRead = 512L, hasAssistant = false))
        assertEquals(listOf("in", "out", "cache"), keys)
    }

    // ---- speed segment: output rate from tokens out and request duration ----

    @Test
    fun collapsedKeysShowSpeedWithDurationAndCacheZero() {
        val keys = turnFooterCollapsedSegmentKeys(
            summary(
                cacheRead = 0L,
                tokensIn = 1_200_000L,
                tokensOut = 850_000L,
                requestDurationMs = 5_000L,
            ),
        )
        assertEquals(listOf("in", "out", "speed"), keys)
    }

    @Test
    fun collapsedKeysFullOrderWithCacheAndSpeed() {
        val keys = turnFooterCollapsedSegmentKeys(
            summary(
                cacheRead = 300_000L,
                tokensIn = 1_200_000L,
                tokensOut = 850_000L,
                requestDurationMs = 5_000L,
            ),
        )
        assertEquals(listOf("in", "out", "cache", "speed"), keys)
    }

    @Test
    fun speedRequiresPositiveOutputAndDuration() {
        assertEquals(850_000.0 * 1000.0 / 5_000L, turnFooterRate(850_000L, 5_000L)!!, 0.0001)
        assertNull(turnFooterRate(0L, 5_000L))
        assertNull(turnFooterRate(-1L, 5_000L))
        assertNull(turnFooterRate(50L, 0L))
        assertNull(turnFooterRate(50L, -10L))
        assertNull(turnFooterRate(null, 5_000L))
        assertNull(turnFooterRate(50L, null))
        // Speed key appears only when both inputs yield a rate.
        assertEquals(
            listOf("in", "out"),
            turnFooterCollapsedSegmentKeys(summary(tokensOut = 0L, requestDurationMs = 5_000L)),
        )
        assertEquals(
            listOf("in", "out"),
            turnFooterCollapsedSegmentKeys(summary(tokensOut = 50L, requestDurationMs = 0L)),
        )
    }

    @Test
    fun selectKeysHidesSpeedFirstUnderWidthPressure() {
        val keys = listOf("in", "out", "cache", "speed")
        val widths = mapOf("in" to 40, "out" to 50, "cache" to 90, "speed" to 70)
        // 250 + 3*10 gap = 280 fits every segment.
        assertEquals(keys, selectTurnFooterSegmentKeys(keys, widths, 280, 10))
        // 270 is one pixel short: speed (the last/tallest optional segment) drops.
        assertEquals(listOf("in", "out", "cache"), selectTurnFooterSegmentKeys(keys, widths, 270, 10))
        // Extreme shortage still keeps in/out/cache; only speed disappears.
        assertEquals(listOf("in", "out", "cache"), selectTurnFooterSegmentKeys(keys, widths, 0, 10))
        assertEquals(listOf("in", "out", "cache"), selectTurnFooterSegmentKeys(keys, widths, -20, 10))
    }

    @Test
    fun selectKeysNeverDropsCoreSegmentsWhenSpeedAbsent() {
        val keys = listOf("in", "out", "cache")
        val widths = mapOf("in" to 400, "out" to 400, "cache" to 400)
        assertEquals(keys, selectTurnFooterSegmentKeys(keys, widths, 10, 10))
        assertEquals(emptyList<String>(), selectTurnFooterSegmentKeys(emptyList(), emptyMap(), 0, 0))
    }
}
