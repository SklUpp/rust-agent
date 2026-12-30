package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CompactionUxTest {
    private fun idleState() = AgentChatUiState(
        connecting = false,
        connected = true,
        sessionId = "s1",
        model = "openai/gpt-5",
    )

    @Test
    fun bannerThresholdIsInclusiveAtEightyFivePercent() {
        assertFalse(shouldShowCompactionBanner(null))
        assertFalse(shouldShowCompactionBanner(84))
        assertTrue(shouldShowCompactionBanner(85))
        assertTrue(shouldShowCompactionBanner(100))
    }

    @Test
    fun manualCompactionRequiresIdleConnectedSessionAndNoInFlightRequest() {
        assertTrue(canRequestManualCompaction(idleState()))
        assertFalse(canRequestManualCompaction(idleState().copy(connecting = true)))
        assertFalse(canRequestManualCompaction(idleState().copy(connected = false)))
        assertFalse(canRequestManualCompaction(idleState().copy(running = true)))
        assertFalse(canRequestManualCompaction(idleState().copy(sessionBusy = true)))
        assertFalse(canRequestManualCompaction(idleState().copy(compactionInFlight = true)))
        assertFalse(canRequestManualCompaction(idleState().copy(sessionId = null)))
        assertFalse(canRequestManualCompaction(idleState().copy(sessionId = "  ")))
        assertFalse(canRequestManualCompaction(idleState().copy(model = "")))
        assertFalse(
            canRequestManualCompaction(
                idleState().copy(sessionInfo = UiSessionInfo(corrupt = true)),
            ),
        )
    }

    @Test
    fun compactionFeedbackRequiresPositiveTokenCounts() {
        assertEquals(CompactionFeedback(120_000L, 30_000L), compactionFeedbackFor(120_000L, 30_000L))
        assertNull(compactionFeedbackFor(0L, 30_000L))
        assertNull(compactionFeedbackFor(120_000L, 0L))
        assertNull(compactionFeedbackFor(-1L, 30L))
    }

    @Test
    fun compactionDeltaFormatsBeforeArrowAfterWithCompactTokens() {
        assertEquals("120.0k → 30.0k", formatCompactionDelta(CompactionFeedback(120_000L, 30_000L)))
        assertEquals("950 → 500", formatCompactionDelta(CompactionFeedback(950L, 500L)))
        assertEquals("1.5M → 2.0k", formatCompactionDelta(CompactionFeedback(1_500_000L, 2_000L)))
    }
}
