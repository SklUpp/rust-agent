package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AssistantFooterMetricsTest {

    @Test
    fun rateRequiresBothOutputAndDurationGates() {
        // Boundaries: exactly 5 output tokens and 500ms pass the gates.
        assertEquals(10.0, assistantFooterRate(5L, 500L)!!, 0.0001)
        assertEquals(50.0, assistantFooterRate(100L, 2_000L)!!, 0.0001)
        assertNull(assistantFooterRate(4L, 500L))
        assertNull(assistantFooterRate(4L, 10_000L))
        assertNull(assistantFooterRate(5L, 499L))
        assertNull(assistantFooterRate(100L, 499L))
        assertNull(assistantFooterRate(null, 1_000L))
        assertNull(assistantFooterRate(10L, null))
        assertNull(assistantFooterRate(10L, 0L))
    }

    @Test
    fun footerTokensSeparateInputOutputAndPositiveCacheRead() {
        val message = ChatMessage(
            id = "a1",
            role = "assistant",
            text = "done",
            tokensIn = 100L,
            tokensOut = 20L,
            cacheRead = 30L,
            cost = 0.5,
        )
        val tokens = assistantFooterTokens(message)
        assertEquals(
            listOf(
                AssistantFooterTokenKind.Input,
                AssistantFooterTokenKind.Output,
                AssistantFooterTokenKind.CacheRead,
            ),
            tokens.map { it.kind },
        )
        assertEquals(listOf(100L, 20L, 30L), tokens.map { it.count })
        // total_prompt = input_tokens + cache_read_tokens; the input bucket
        // stays raw input and cache reads stay a separate segment.
        val input = tokens.first { it.kind == AssistantFooterTokenKind.Input }.count
        val cacheRead = tokens.first { it.kind == AssistantFooterTokenKind.CacheRead }.count
        assertEquals(130L, input + cacheRead)
    }

    @Test
    fun footerTokensOmitMissingOutputAndNonPositiveCacheRead() {
        val noCache = ChatMessage(
            id = "a2",
            role = "assistant",
            text = "done",
            tokensIn = 12L,
            cacheRead = 0L,
        )
        assertEquals(
            listOf(AssistantFooterTokenKind.Input),
            assistantFooterTokens(noCache).map { it.kind },
        )
        assertTrue(assistantFooterTokens(ChatMessage(id = "a3", role = "assistant", text = "done")).isEmpty())
    }

    @Test
    fun footerTokensIgnoreCostAndPremiumRequestsOnMessage() {
        // Cost/premium fields on the message never surface as footer
        // segments: the footer renders token buckets only, no dollar cost.
        val message = ChatMessage(
            id = "a4",
            role = "assistant",
            text = "done",
            tokensIn = 40L,
            tokensOut = 8L,
            cost = 1.25,
            premiumRequests = 3L,
        )
        assertEquals(
            listOf(AssistantFooterTokenKind.Input, AssistantFooterTokenKind.Output),
            assistantFooterTokens(message).map { it.kind },
        )
    }
}
