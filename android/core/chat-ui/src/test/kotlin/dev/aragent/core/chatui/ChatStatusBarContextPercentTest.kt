package dev.aragent.core.chatui

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatStatusBarContextPercentTest {

    @Test
    fun underOnePercentWhenRoundedZeroButUsageAboveZero() {
        assertTrue(contextUsageUnderOnePercent(contextPercent = 0, contextUsedTokens = 1L))
        assertTrue(contextUsageUnderOnePercent(contextPercent = 0, contextUsedTokens = 12_345L))
    }

    @Test
    fun notUnderOnePercentAtZeroUsage() {
        assertFalse(contextUsageUnderOnePercent(contextPercent = 0, contextUsedTokens = 0L))
        assertFalse(contextUsageUnderOnePercent(contextPercent = 0, contextUsedTokens = null))
    }

    @Test
    fun notUnderOnePercentAtNonZeroPercent() {
        assertFalse(contextUsageUnderOnePercent(contextPercent = 1, contextUsedTokens = 12_345L))
        assertFalse(contextUsageUnderOnePercent(contextPercent = 42, contextUsedTokens = 12_345L))
    }

    @Test
    fun notUnderOnePercentWhenPercentUnknown() {
        assertFalse(contextUsageUnderOnePercent(contextPercent = null, contextUsedTokens = 12_345L))
        assertFalse(contextUsageUnderOnePercent(contextPercent = null, contextUsedTokens = null))
    }
}
