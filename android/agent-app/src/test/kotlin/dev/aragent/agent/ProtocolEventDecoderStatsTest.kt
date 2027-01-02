package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ProtocolEventDecoderStatsTest {

    @Test
    fun freshSessionStatsStartZeroed() {
        // The value createSession/resetActiveSession install.
        val stats = UiSessionStats()
        assertEquals(0L, stats.turns)
        assertEquals(0L, stats.userMessages)
        assertEquals(0L, stats.assistantMessages)
        assertEquals(0L, stats.toolResults)
        assertEquals(0L, stats.toolErrors)
        assertEquals(0L, stats.toolCalls)
        assertNull(stats.tokensIn)
        assertNull(stats.tokensOut)
        assertNull(stats.cacheReadTokens)
        assertNull(stats.reasoningTokens)
        assertNull(stats.totalTokens)
        assertNull(stats.cost)
        assertNull(stats.premiumRequests)
        assertNull(stats.durationMs)
    }

    @Test
    fun accumulateAssistantStatsFoldsUsageTotals() {
        val first = accumulateAssistantStats(
            UiSessionStats(),
            AssistantUsage(
                inputTokens = 10, outputTokens = 3, cacheReadTokens = 7,
                reasoningTokens = 5, durationMs = 50,
                cost = 0.25, premiumRequests = 2,
            ),
            toolCallCount = 2,
        )
        assertEquals(1L, first.assistantMessages)
        assertEquals(2L, first.toolCalls)
        assertEquals(10L, first.tokensIn)
        assertEquals(3L, first.tokensOut)
        assertEquals(7L, first.cacheReadTokens)
        assertEquals(5L, first.reasoningTokens)
        // totalTokens = in+out+cache-read (no reasoning).
        assertEquals(20L, first.totalTokens)
        assertEquals(0.25, first.cost!!, 0.0)
        assertEquals(2L, first.premiumRequests)
        assertEquals(50L, first.durationMs)

        // Second message accumulates; unreported fields stay put.
        val second = accumulateAssistantStats(
            first,
            AssistantUsage(inputTokens = 5, outputTokens = 2),
            toolCallCount = 0,
        )
        assertEquals(2L, second.assistantMessages)
        assertEquals(2L, second.toolCalls)
        assertEquals(15L, second.tokensIn)
        assertEquals(5L, second.tokensOut)
        assertEquals(7L, second.cacheReadTokens)
        assertEquals(27L, second.totalTokens)
        assertEquals(0.25, second.cost!!, 0.0)
        assertEquals(2L, second.premiumRequests)
        assertEquals(50L, second.durationMs)

        // No usage: counts only, totals untouched (still null).
        val noUsage = accumulateAssistantStats(UiSessionStats(), usage = null, toolCallCount = 1)
        assertEquals(1L, noUsage.assistantMessages)
        assertEquals(1L, noUsage.toolCalls)
        assertNull(noUsage.tokensIn)
        assertNull(noUsage.totalTokens)
        assertNull(noUsage.cost)
        assertNull(noUsage.premiumRequests)
        assertNull(noUsage.durationMs)
    }

    @Test
    fun accumulateAssistantStatsCacheOnlyUsage() {
        // Cache counters alone (no input/output reported) still
        // accumulate and contribute to totalTokens; unreported
        // fields stay null instead of forcing zero.
        val first = accumulateAssistantStats(
            UiSessionStats(),
            AssistantUsage(cacheReadTokens = 7),
            toolCallCount = 0,
        )
        assertNull(first.tokensIn)
        assertNull(first.tokensOut)
        assertEquals(7L, first.cacheReadTokens)
        assertEquals(7L, first.totalTokens)

        val second = accumulateAssistantStats(
            first,
            AssistantUsage(inputTokens = 10, cacheReadTokens = 3),
            toolCallCount = 1,
        )
        assertEquals(10L, second.tokensIn)
        assertNull(second.tokensOut)
        // UI never sums cache reads: the latest reported value wins.
        assertEquals(3L, second.cacheReadTokens)
        assertEquals(20L, second.totalTokens)
    }
}
