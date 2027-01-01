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
        generationMs: Long? = null,
    ) = ChatTurnSummary(
        hasAssistant = true,
        tokensIn = tokensIn,
        tokensOut = tokensOut,
        cacheRead = cacheRead,
        requestDurationMs = requestDurationMs,
        generationMs = generationMs,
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
        assertEquals(1_000L, turnFooterShownTimestamp(completed.copy(finishedAt = null)))
        listOf(ChatTurnOutcome.Cancelled, ChatTurnOutcome.Interrupted, ChatTurnOutcome.Failed).forEach {
            val nonCompleted = completed.copy(outcome = it)
            assertEquals(1_000L, turnFooterShownTimestamp(nonCompleted))
            assertEquals(2_000L, turnFooterShownTimestamp(nonCompleted.copy(startedAt = null)))
        }
    }

    // ---- plan 2.1 right side: icon segments with air spacing, no separators ----

    @Test
    fun speedDropsFirstWhenRowTooNarrow() {
        val keys = listOf("in", "out", "cache", "speed")
        val widths = mapOf("in" to 40, "out" to 50, "cache" to 90, "speed" to 70)
        assertEquals(
            listOf("in", "out", "cache"),
            selectTurnFooterSegmentKeys(keys, widths, 270, 10),
        )
        assertEquals(keys, selectTurnFooterSegmentKeys(keys, widths, 1000, 10))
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
        val keys = turnFooterCollapsedSegmentKeys(summary(cacheRead = 512L).copy(hasAssistant = false))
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

    // ---- generation_ms denominator and rate floors ----

    @Test
    fun ratePrefersGenerationMsOverRequestDuration() {
        val preferred = summary(
            tokensOut = 1_000L,
            requestDurationMs = 10_000L,
            generationMs = 2_000L,
        )
        assertEquals(2_000L, turnFooterDurationMs(preferred))
        assertEquals(500.0, turnFooterRate(preferred.tokensOut, turnFooterDurationMs(preferred))!!, 0.0001)
        assertEquals(
            listOf("in", "out", "speed"),
            turnFooterCollapsedSegmentKeys(preferred),
        )

        val fallback = preferred.copy(generationMs = null)
        assertEquals(10_000L, turnFooterDurationMs(fallback))
        assertEquals(100.0, turnFooterRate(fallback.tokensOut, turnFooterDurationMs(fallback))!!, 0.0001)
        assertEquals(listOf("in", "out", "speed"), turnFooterCollapsedSegmentKeys(fallback))
    }

    @Test
    fun speedUsesOnlyTimedRequestsWhenTimedSpanExists() {
        val mixed = summary(tokensOut = 188L, generationMs = 465L).copy(
            timedTokensOut = 81L,
            timedGenerationMs = 465L,
        )
        assertEquals(81.0 * 1000.0 / 465.0, turnFooterSpeedRate(mixed)!!, 0.0001)
        assertEquals(465L, turnFooterDurationMs(mixed))
        // A half-reported timed pair falls back to the legacy rate
        // instead of returning null.
        val half = summary(tokensOut = 188L, generationMs = 465L).copy(
            timedTokensOut = null,
            timedGenerationMs = 465L,
        )
        assertEquals(188.0 * 1000.0 / 465.0, turnFooterSpeedRate(half)!!, 0.0001)
    }

    @Test
    fun rateHidesBelowFiveTokensOrUnderOneHundredMs() {
        assertNull(turnFooterRate(4L, 5_000L))
        assertNull(turnFooterRate(0L, 5_000L))
        assertNull(turnFooterRate(-1L, 5_000L))
        assertNull(turnFooterRate(50L, 99L))
        assertNull(turnFooterRate(50L, 0L))
        assertNull(turnFooterRate(50L, -10L))
        assertEquals(50.0, turnFooterRate(5L, 100L)!!, 0.0001)
        assertEquals(500.0, turnFooterRate(50L, 100L)!!, 0.0001)

        assertEquals(
            listOf("in", "out"),
            turnFooterCollapsedSegmentKeys(
                summary(tokensOut = 4L, requestDurationMs = 5_000L, generationMs = 2_000L),
            ),
        )
        assertEquals(
            listOf("in", "out"),
            turnFooterCollapsedSegmentKeys(
                summary(tokensOut = 50L, requestDurationMs = 5_000L, generationMs = 99L),
            ),
        )
        // A present-but-zero generationMs is not silently replaced by the
        // longer request duration: the floor hides the rate instead.
        assertEquals(
            listOf("in", "out"),
            turnFooterCollapsedSegmentKeys(
                summary(tokensOut = 50L, requestDurationMs = 5_000L, generationMs = 0L),
            ),
        )
    }

    @Test
    fun inputArrowUsesCleanUncachedInputSeparateFromCacheRead() {
        val clean = summary(tokensIn = 100L, cacheRead = 300L, tokensOut = 20L)
        assertEquals(100L, messagePromptTokens(clean.tokensIn))
        assertEquals(300L, turnFooterCacheRead(clean))
        assertEquals(listOf("in", "out", "cache"), turnFooterCollapsedSegmentKeys(clean))
        // The collapsed `in` segment reads tokensIn verbatim; cache read
        // stays its own segment and never folds back into the prompt.
        assertEquals(100L, messagePromptTokens(clean.tokensIn))
        assertEquals(300L, turnFooterCacheRead(clean.copy(tokensIn = 100L, cacheRead = 300L)))
    }
}
