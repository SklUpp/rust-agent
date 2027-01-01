package dev.aragent.agent

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** ATT-45 step 2 (review fix): the top-bar context pill must reflect
 *  each ended turn using the LAST single request's prompt load against
 *  the stored engine-reported window — never the turn summary's
 *  cross-step Σ usage (40k+45k+50k must read 25%, not 67%). Live
 *  `assistant.message` frames carry the authoritative `context`
 *  object (percent/used/window/breakdown); a completed
 *  `turn.finished` refreshes percent/used from the recorded
 *  last-request tokens when the final reply carried no context
 *  object. Failed/cancelled turns and usage-less finishes invent
 *  nothing. The sequence is driven through the real decoder into
 *  the same pure folds the ViewModel handlers apply. */
@Suppress("LongParameterList")
class Att45ContextRefreshTest {

    private fun obj(raw: String): JsonObject = Json.parseToJsonElement(raw).jsonObject

    private fun assistantJson(
        seq: Long,
        inputTokens: Long?,
        contextUsedTokens: Long?,
        window: Long?,
        cacheReadTokens: Long? = null,
        breakdownConversation: Long? = null,
    ): String {
        val usage = if (inputTokens == null && cacheReadTokens == null) {
            ""
        } else {
            val parts = listOfNotNull(
                inputTokens?.let { """"input_tokens":$it""" },
                cacheReadTokens?.let { """"cache_read_tokens":$it""" },
            )
            """"usage":{${parts.joinToString(",")}},"""
        }
        val context = if (contextUsedTokens == null) {
            ""
        } else {
            """"context":{"used_tokens":$contextUsedTokens,"window":$window""" +
                (if (breakdownConversation != null) {
                    ""","breakdown":{"system":10,"tools":20,"conversation":""" +
                        "$breakdownConversation," +
                        """"tool_results":5,"summary":3,"estimated":true}"""
                } else {
                    ""
                }) +
                "},"
        }
        return """{"type":"assistant.message","session_id":"s1","seq":$seq,"ts":100,""" +
            """"turn_id":"t1","text":"hi",$usage""" +
            """ "model":"m1",$context"step_index":0}"""
    }

    private fun turnFinishedJson(
        status: String,
        summaryInputTokens: Long?,
    ): String {
        val usageField = if (summaryInputTokens == null) {
            ""
        } else {
            """"usage":{"input_tokens":$summaryInputTokens},"""
        }
        return """{"type":"turn.finished","session_id":"s1","seq":9,"ts":300,""" +
            """"turn_id":"t1","status":"$status",""" +
            """"summary":{"turn_id":"t1","started_at":90,"finished_at":300,""" +
            """"status":"$status",$usageField"seq_start":1,"seq_end":9,""" +
            """"tool_calls":0,"tool_errors":0,"model":"m1"}}"""
    }

    /** Decodes a batch through the real decoder and folds each event
     *  into [state] exactly as the ViewModel handlers do: per-message
     *  last-request prompt recording, live context wholesale fold,
     *  and the completed-turn refresh from recorded tokens + the
     *  stored window. */
    private fun foldSequence(
        state: AgentChatUiState,
        raws: List<String>,
    ): AgentChatUiState {
        var current = state
        val decoder = ProtocolEventDecoder(
            canAcceptDelta = { true },
            appendDelta = {},
            appendReasoning = {},
            isStaleBatch = { _, _ -> false },
            applyEvent = { event ->
                current = when (event) {
                    is AgentEvent.AssistantMessage -> {
                        val withPrompt = stateWithLastAssistantPrompt(current, event.usage)
                        stateWithContextUpdate(withPrompt, contextUpdate(event.context))
                    }
                    is AgentEvent.ContextCompacted -> {
                        val update = contextUpdate(event.context)
                        when {
                            update?.percent != null -> stateWithContextUpdate(current, update)
                            update?.breakdown != null -> current.copy(
                                contextUsedTokens = update.usedTokens,
                                contextBreakdown = update.breakdown,
                                contextWindowTokens =
                                    update.window ?: current.contextWindowTokens,
                            )
                            else -> current
                        }
                    }
                    is AgentEvent.TurnFinished ->
                        stateWithTurnFinishedContext(current, event.status)
                    is AgentEvent.TurnStarted,
                    is AgentEvent.UserMessage,
                    -> stateWithoutLastAssistantPrompt(current)
                    else -> current
                }
                true
            },
        )
        assertTrue(decoder.applyEvents(raws.map(::obj), batchEpoch = 1))
        return current
    }

    @Test
    fun contextUpdateDecodesEngineWindowVerbatim() {
        val update = contextUpdate(
            ContextUsage(usedTokens = 50_000, window = 200_000, percent = 25),
        )
        assertNotNull(update)
        assertEquals(25, update!!.percent)
        assertEquals(50_000L, update.usedTokens)
        assertEquals(200_000L, update.window)
        assertNull(contextUpdate(null))
    }

    @Test
    fun multiStepTurnKeepsLastStepPercentNotCumulativeSummary() {
        // 40k / 45k / 50k single-request loads on a 200k window; the
        // live final frame says 25%. The completed finish must keep
        // 25% — the summary Σ (135k -> 67%) must never be used.
        val steps = listOf(
            assistantJson(
                seq = 5, inputTokens = 40_000, contextUsedTokens = 40_000, window = 200_000,
            ),
            assistantJson(
                seq = 6, inputTokens = 45_000, contextUsedTokens = 45_000, window = 200_000,
            ),
            assistantJson(
                seq = 7, inputTokens = 50_000, contextUsedTokens = 50_000, window = 200_000,
            ),
        )
        val afterSteps = foldSequence(AgentChatUiState(sessionId = "s1"), steps)
        assertEquals(25, afterSteps.contextPercent)
        assertEquals(50_000L, afterSteps.contextUsedTokens)
        assertEquals(200_000L, afterSteps.contextWindowTokens)
        assertEquals(50_000L, afterSteps.lastAssistantPromptTokens)

        val finished = foldSequence(
            afterSteps,
            listOf(turnFinishedJson(status = "completed", summaryInputTokens = 135_000)),
        )
        assertEquals(25, finished.contextPercent)
        assertEquals(50_000L, finished.contextUsedTokens)
    }

    @Test
    fun contextLessFinalReplyRefreshesFromLastRequestAndStoredWindow() {
        val steps = listOf(
            assistantJson(
                seq = 5, inputTokens = 40_000, contextUsedTokens = 40_000, window = 200_000,
            ),
            assistantJson(
                seq = 6, inputTokens = 45_000, contextUsedTokens = null, window = null,
            ),
            assistantJson(
                seq = 7, inputTokens = 50_000, contextUsedTokens = null, window = null,
            ),
        )
        val afterSteps = foldSequence(AgentChatUiState(sessionId = "s1"), steps)
        // Prior live frame still on screen; last request recorded.
        assertEquals(20, afterSteps.contextPercent)
        assertEquals(50_000L, afterSteps.lastAssistantPromptTokens)
        assertEquals(200_000L, afterSteps.contextWindowTokens)

        val finished = foldSequence(
            afterSteps,
            listOf(turnFinishedJson(status = "completed", summaryInputTokens = 135_000)),
        )
        assertEquals(25, finished.contextPercent)
        assertEquals(50_000L, finished.contextUsedTokens)
    }

    @Test
    fun endOfTurnRefreshUsesLiveFrameWindowAndNumerator() {
        // 30k input + 10k cache-read = 40k single-request prompt
        // tokens; live frame (200k window) at turn end refreshes to
        // 20% from those recorded tokens.
        val afterReply = foldSequence(
            AgentChatUiState(sessionId = "s1"),
            listOf(
                assistantJson(
                    seq = 5,
                    inputTokens = 30_000,
                    contextUsedTokens = 40_000,
                    window = 200_000,
                    cacheReadTokens = 10_000,
                ),
            ),
        )
        assertEquals(40_000L, afterReply.lastAssistantPromptTokens)
        assertEquals(200_000L, afterReply.contextWindowTokens)

        val finished = foldSequence(
            afterReply.copy(contextPercent = 10, contextUsedTokens = 20_000),
            listOf(turnFinishedJson(status = "completed", summaryInputTokens = 40_000)),
        )
        assertEquals(20, finished.contextPercent)
        assertEquals(40_000L, finished.contextUsedTokens)
        // Breakdown is an estimate this fold cannot supply: kept.
        assertNull(finished.contextBreakdown)
    }

    @Test
    fun failedAndCancelledTurnsInventNoContext() {
        val start = AgentChatUiState(
            sessionId = "s1",
            contextPercent = 20,
            contextUsedTokens = 40_000,
            contextWindowTokens = 200_000,
            lastAssistantPromptTokens = 90_000,
        )
        listOf("failed", "cancelled").forEach { status ->
            val after = foldSequence(
                start,
                listOf(turnFinishedJson(status = status, summaryInputTokens = 90_000)),
            )
            assertEquals(20, after.contextPercent)
            assertEquals(40_000L, after.contextUsedTokens)
        }
    }

    @Test
    fun completedTurnWithoutRecordedTokensOrWindowKeepsPriorContext() {
        val start = AgentChatUiState(
            sessionId = "s1",
            contextPercent = 20,
            contextUsedTokens = 40_000,
            contextWindowTokens = 200_000,
        )
        val noTokens = foldSequence(
            start,
            listOf(turnFinishedJson(status = "completed", summaryInputTokens = 135_000)),
        )
        assertEquals(20, noTokens.contextPercent)
        assertEquals(40_000L, noTokens.contextUsedTokens)

        val windowless = AgentChatUiState(
            sessionId = "s1",
            lastAssistantPromptTokens = 30_000,
        )
        val after = foldSequence(
            windowless,
            listOf(turnFinishedJson(status = "completed", summaryInputTokens = 30_000)),
        )
        assertNull(after.contextPercent)
        assertEquals(30_000L, after.contextUsedTokens)
    }

    @Test
    fun sessionResetClearsWindowAndLastPrompt() {
        val loaded = AgentChatUiState(
            sessionId = "s1",
            contextPercent = 20,
            contextUsedTokens = 40_000,
            contextWindowTokens = 200_000,
            lastAssistantPromptTokens = 40_000,
        )
        val cleared = loaded.withoutContextState()
        assertNull(cleared.contextPercent)
        assertEquals(0L, cleared.contextUsedTokens)
        assertNull(cleared.contextBreakdown)
        assertNull(cleared.contextWindowTokens)
        assertNull(cleared.lastAssistantPromptTokens)
    }

    @Test
    fun turnStartAndUserMessageClearLastPromptOnly() {
        val loaded = AgentChatUiState(
            sessionId = "s1",
            contextPercent = 20,
            contextUsedTokens = 40_000,
            contextWindowTokens = 200_000,
            lastAssistantPromptTokens = 40_000,
        )
        val startedJson = """{"type":"turn.started","session_id":"s1","turn_id":"t2"}"""
        val afterStart = foldSequence(loaded, listOf(startedJson))
        assertNull(afterStart.lastAssistantPromptTokens)
        assertEquals(20, afterStart.contextPercent)
        assertEquals(200_000L, afterStart.contextWindowTokens)

        val userJson = """{"type":"user.message","session_id":"s1","seq":12,"ts":400,""" +
            """"turn_id":"t2","text":"again"}"""
        val afterUser = foldSequence(loaded, listOf(userJson))
        assertNull(afterUser.lastAssistantPromptTokens)
        assertEquals(20, afterUser.contextPercent)
    }

    @Test
    fun liveContextFramesReplacePercentUsedWindowAndBreakdownWholesale() {
        val breakdownState = foldSequence(
            AgentChatUiState(sessionId = "s1"),
            listOf(
                assistantJson(
                    seq = 5,
                    inputTokens = 40_000,
                    contextUsedTokens = 40_000,
                    window = 200_000,
                    breakdownConversation = 12_345,
                ),
            ),
        )
        assertEquals(20, breakdownState.contextPercent)
        assertEquals(200_000L, breakdownState.contextWindowTokens)
        assertNotNull(breakdownState.contextBreakdown)
        assertEquals(12_345L, breakdownState.contextBreakdown!!.conversation)

        val cleared = foldSequence(
            breakdownState,
            listOf(
                assistantJson(
                    seq = 6, inputTokens = null, contextUsedTokens = null, window = null,
                ),
            ),
        )
        // A context-less reply leaves the prior frame untouched, but
        // the usage-less request clears the recorded last prompt: the
        // final reply's load is this request alone.
        assertEquals(20, cleared.contextPercent)
        assertEquals(200_000L, cleared.contextWindowTokens)
        assertEquals(12_345L, cleared.contextBreakdown!!.conversation)
        assertNull(cleared.lastAssistantPromptTokens)
    }

    @Test
    fun usageLessFinalReplyKeepsLivePercentAtTurnEnd() {
        // Step 1 records 40k prompt tokens; the final reply carries a
        // live context frame (50k/200k = 25%) but NO usage. The
        // completed finish must keep the live 25% — stale step-1
        // tokens (40k -> 20%) must not regress it.
        val steps = listOf(
            assistantJson(
                seq = 5, inputTokens = 40_000, contextUsedTokens = 40_000, window = 200_000,
            ),
            assistantJson(
                seq = 6, inputTokens = null, contextUsedTokens = 50_000, window = 200_000,
            ),
        )
        val afterSteps = foldSequence(AgentChatUiState(sessionId = "s1"), steps)
        assertEquals(25, afterSteps.contextPercent)
        assertEquals(50_000L, afterSteps.contextUsedTokens)
        assertNull(afterSteps.lastAssistantPromptTokens)

        val finished = foldSequence(
            afterSteps,
            listOf(turnFinishedJson(status = "completed", summaryInputTokens = 40_000)),
        )
        assertEquals(25, finished.contextPercent)
        assertEquals(50_000L, finished.contextUsedTokens)
    }

    @Test
    fun compactedBreakdownOnlyFramePreservesStoredWindow() {
        // Percent-less compacted frame (window null in the payload):
        // used/breakdown refresh, prior percent and window stay.
        val start = AgentChatUiState(
            sessionId = "s1",
            contextPercent = 25,
            contextUsedTokens = 50_000,
            contextWindowTokens = 200_000,
        )
        val compactedJson = """{"type":"session.compacted","session_id":"s1","seq":8,""" +
            """"ts":200,"compacted_until_seq":3,"tokens_before":50000,""" +
            """"tokens_after":10000,"context":{"used_tokens":10000,""" +
            """"breakdown":{"system":1,"tools":2,"conversation":3000,""" +
            """"tool_results":4,"summary":5,"estimated":true}}}"""
        val after = foldSequence(start, listOf(compactedJson))
        assertEquals(25, after.contextPercent)
        assertEquals(10_000L, after.contextUsedTokens)
        assertEquals(200_000L, after.contextWindowTokens)
        assertEquals(3_000L, after.contextBreakdown!!.conversation)
    }
}
