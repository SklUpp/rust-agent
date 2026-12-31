package dev.aragent.agent

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test

class RetryWaitUiTest {

    private val retryWait = AgentEvent.RetryWait(
        sessionId = "s1",
        turnId = "t1",
        attempt = 2,
        delayMs = 1_500L,
        reason = "RateLimited",
    )

    @Test
    fun retryWaitEventSetsEphemeralStatusWithLocalDeadline() {
        val next = retryWaitAfterEvent(current = null, event = retryWait, nowMs = 10_000L)
        assertNotNull(next)
        assertEquals(2, next!!.attempt)
        assertEquals(1_500L, next.delayMs)
        assertEquals(11_500L, next.deadlineMs)
        assertEquals("RateLimited", next.reason)
        assertEquals("t1", next.turnId)
    }

    @Test
    fun laterAttemptOrTerminalEventSupersedesRetryStatus() {
        val active = retryWaitAfterEvent(null, retryWait, nowMs = 10_000L)
        val superseding = listOf(
            AgentEvent.TurnStarted("s1", "t1"),
            AgentEvent.AssistantDelta("s1", "t1", "hi"),
            AgentEvent.AssistantReasoningDelta("s1", "t1", "why"),
            AgentEvent.AssistantMessage("s1", 7, 100, "t1", "hi"),
            AgentEvent.ToolStarted("s1", "c1", "bash"),
            AgentEvent.ToolResult("s1", 9, 200, "c1", ok = true),
            AgentEvent.TurnFinished("s1", 10, 210, "t1", TurnStatus.Cancelled),
            AgentEvent.SessionRewound("s1", targetSeq = 5),
            AgentEvent.ContextCompacted("s1", 12, 230, compactedUntilSeq = 8),
        )
        superseding.forEach { event ->
            assertNull(event::class.simpleName, retryWaitAfterEvent(active, event, nowMs = 10_200L))
        }
    }

    @Test
    fun housekeepingEventsKeepRetryStatus() {
        val active = retryWaitAfterEvent(null, retryWait, nowMs = 10_000L)
        val keeping = listOf(
            AgentEvent.ApprovalRequested("r1", "s1", "c1", "bash", "run", tier = ApprovalTier.Routine),
            AgentEvent.AskRequested("r2", "s1", "c2", emptyList()),
            AgentEvent.SessionRenamed("s1", 11, 220, "New"),
            AgentEvent.TtsrInjection("s1", 13, 240, "t1", listOf("probe-check")),
        )
        keeping.forEach { event ->
            assertEquals(event::class.simpleName, active, retryWaitAfterEvent(active, event, nowMs = 10_200L))
        }
    }

    @Test
    fun decoderMapsRetryWaitAsEphemeralSessionEvent() {
        val raw = Json.parseToJsonElement(
            """
            {
                "type": "turn.retry_wait",
                "session_id": "s1",
                "turn_id": "t1",
                "attempt": 1,
                "delay_ms": 750,
                "reason": "Timeout"
            }
            """.trimIndent(),
        ).jsonObject
        val decoded = decodeAgentEvent(raw)
        assertEquals(AgentEvent.RetryWait("s1", "t1", 1, 750L, "Timeout"), decoded)
        assertEquals("s1", decoded?.sessionIdOrNull())
        assertNull(decoded?.durableSeqOrNull())
    }

    @Test
    fun remainingSecondsCeilsAndClampsToZero() {
        assertEquals(0L, retryWaitRemainingSeconds(-1L))
        assertEquals(0L, retryWaitRemainingSeconds(0L))
        assertEquals(1L, retryWaitRemainingSeconds(1L))
        assertEquals(1L, retryWaitRemainingSeconds(1_000L))
        assertEquals(2L, retryWaitRemainingSeconds(1_001L))
        assertEquals(1_500L, retryWaitRemainingSeconds(1_499_001L))
    }
}
