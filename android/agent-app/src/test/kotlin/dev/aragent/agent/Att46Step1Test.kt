package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** ATT-46 Step 1 pure seams for the UI/VM fixes. */
class Att46Step1Test {

    @Test
    fun progressUpdateFenceRejectsLateCallbacksAfterFinishAndInvalidate() {
        val fence = ProgressUpdateFence()
        val first = fence.begin()
        assertTrue(fence.isCurrent(first))
        assertTrue(fence.finish(first))
        assertFalse(fence.isCurrent(first))

        val second = fence.begin()
        assertTrue(fence.isCurrent(second))
        fence.invalidate()
        assertFalse(fence.isCurrent(second))
        assertFalse(fence.finish(second))

        val third = fence.begin()
        assertFalse(fence.finish(second))
        assertTrue(fence.isCurrent(third))
        assertTrue(fence.finish(third))
    }

    @Test
    fun lastRequestCacheReadUsesSingleRequestAndClearsAtTurnBoundaries() {
        val empty = AgentChatUiState(sessionId = "s1")
        val recorded = stateWithLastRequestCacheRead(
            empty,
            ModelUsage(cacheReadTokens = 12_000L),
        )
        assertEquals(12_000L, recorded.lastRequestCacheReadTokens)

        // A usage-less final request clears the cache-read record.
        val cleared = stateWithLastRequestCacheRead(recorded, null)
        assertNull(cleared.lastRequestCacheReadTokens)
        assertNull(stateWithLastRequestCacheRead(empty, null).lastRequestCacheReadTokens)

        val atBoundary = stateWithoutLastAssistantPrompt(
            recorded.copy(lastAssistantPromptTokens = 50_000L),
        )
        assertNull(atBoundary.lastAssistantPromptTokens)
        assertNull(atBoundary.lastRequestCacheReadTokens)

        assertNull(recorded.withoutContextState().lastRequestCacheReadTokens)
    }

    @Test
    fun failedRewindNeverResyncsWhileRunningAndProbesIdleCase() {
        assertFalse(rewindFailureMayResync(localRunning = true, probedRunning = null))
        assertFalse(rewindFailureMayResync(localRunning = true, probedRunning = false))
        assertFalse(rewindFailureMayResync(localRunning = false, probedRunning = true))
        assertTrue(rewindFailureMayResync(localRunning = false, probedRunning = false))
        assertTrue(rewindFailureMayResync(localRunning = false, probedRunning = null))
    }

    @Test
    fun mcpResponseAppliesOnlyToCurrentGenerationAndSession() {
        assertTrue(mcpResponseApplies(2L, 2L, "s1", "s1"))
        assertFalse(mcpResponseApplies(1L, 2L, "s1", "s1"))
        assertFalse(mcpResponseApplies(2L, 2L, "s1", "s2"))
        assertFalse(mcpResponseApplies(2L, 2L, null, "s1"))
        assertTrue(mcpResponseApplies(2L, 2L, null, null))
    }

    @Test
    fun restoredCustomThinkingPersistsOnlyWhenLadderChangesValue() {
        assertEquals(
            RestoredCustomThinking("high", "high", true),
            resolveRestoredCustomThinking("custom-x", "custom-x", listOf("low", "high")),
        )
        assertEquals(
            RestoredCustomThinking("high", "low", false),
            resolveRestoredCustomThinking("high", "low", listOf("low", "high")),
        )
        assertEquals(
            RestoredCustomThinking(null, "low", true),
            resolveRestoredCustomThinking("\u0001", "low", listOf("low", "high")),
        )
        assertNull(resolveRestoredCustomThinking(null, "low", listOf("low", "high")))
    }

    @Test
    fun safChildLookupFindsExternallyCreatedSiblingAfterMiss() {
        val cache = HashMap<String, String>()
        var providerChildren = mutableMapOf("existing.txt" to "id-1")
        fun refresh(target: MutableMap<String, String>) {
            target.putAll(providerChildren)
        }

        assertNull(resolveSafChild("missing.txt", cache, ::refresh))
        providerChildren = mutableMapOf("existing.txt" to "id-1", "sibling.txt" to "id-2")
        assertEquals("id-2", resolveSafChild("sibling.txt", cache, ::refresh))

        var queries = 0
        assertEquals("id-2", resolveSafChild("sibling.txt", cache) { queries++ })
        assertEquals(0, queries)
    }

    @Test
    fun respondAttemptTrackerOlderTokenCannotEndNewerAttempt() {
        val tracker = RespondAttemptTracker()
        val first = tracker.beginAskAttempt("r1")
        val second = tracker.beginAskAttempt("r1")
        assertFalse(tracker.endAskAttempt("r1", first))
        assertTrue(tracker.endAskAttempt("r1", second))
        assertFalse(tracker.endAskAttempt("r1", second))

        val approvalFirst = tracker.beginApprovalAttempt("a1")
        val approvalSecond = tracker.beginApprovalAttempt("a1")
        assertFalse(tracker.endApprovalAttempt("a1", approvalFirst))
        assertTrue(tracker.endApprovalAttempt("a1", approvalSecond))
        assertFalse(tracker.endApprovalAttempt("a1", approvalSecond))

        tracker.beginAskAttempt("r2")
        tracker.clearAsks()
        val afterClear = tracker.beginAskAttempt("r2")
        assertTrue(tracker.endAskAttempt("r2", afterClear))
    }

    @Test
    fun respondAttemptTrackerIssuesUniqueTokensAcrossThreads() {
        val tracker = RespondAttemptTracker()
        val tokens = java.util.Collections.synchronizedSet(HashSet<Long>())
        val threads = (0 until 4).map { threadIndex ->
            Thread {
                repeat(250) {
                    tokens += tracker.beginApprovalAttempt("r-$threadIndex-$it")
                }
            }
        }
        threads.forEach { it.start() }
        threads.forEach { it.join() }
        assertEquals(1_000, tokens.size)
    }
}
