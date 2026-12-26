package dev.aragent.agent

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ProtocolEventDecoderTest {

    private fun obj(raw: String): JsonObject = Json.parseToJsonElement(raw).jsonObject

    @Test
    fun durableClassificationCoversExactlyFiveKinds() {
        listOf("assistant.message", "tool.result", "turn.finished", "user.message", "session.compacted")
            .forEach { assertTrue(it, isDurableEventType(it)) }
        listOf("turn.started", "session.renamed", "session.rewound", "tool.started", "", "future.kind")
            .forEach { assertFalse(it, isDurableEventType(it)) }
        assertTrue(looksDurablePayload("""{"type":"tool.result"}"""))
        assertFalse(looksDurablePayload("""{"type":"turn.started"}"""))
    }

    @Test
    fun deltaFenceRequiresActiveRunningStartedSession() {
        assertTrue(deltaFenceAccepts("s1", "s1", running = true, activeTurnStarted = true))
        assertFalse(deltaFenceAccepts("s2", "s1", running = true, activeTurnStarted = true))
        assertFalse(deltaFenceAccepts("s1", "s1", running = false, activeTurnStarted = true))
        assertFalse(deltaFenceAccepts("s1", "s1", running = true, activeTurnStarted = false))
        assertFalse(deltaFenceAccepts("s1", null, running = true, activeTurnStarted = true))
    }

    @Test
    fun durableSeqFenceIgnoresAtOrBelowWatermarkOnly() {
        assertTrue(durableSeqIgnored(5, 5))
        assertTrue(durableSeqIgnored(4, 5))
        assertFalse(durableSeqIgnored(6, 5))
        assertFalse(durableSeqIgnored(null, 5))
    }

    @Test
    fun decodeAssistantMessageMapsUsageAndToolCallsFromDto() {
        val decoded = decodeAssistantMessage(
            obj(
                """{"type":"assistant.message","session_id":"s1","seq":7,"ts":100,"turn_id":"t1",""" +
                    """"text":"hi","reasoning":"think","model":"gpt-x",""" +
                    """"tool_calls":[{"id":"c1","name":"bash","arguments":{"cmd":"ls"}}],""" +
                    """"usage":{"input_tokens":10,"output_tokens":3,"cache_read_tokens":7,""" +
                    """"cache_write_tokens":4,"reasoning_tokens":2,"ttft_ms":5,"duration_ms":50,""" +
                    """"cost":0.25,"premium_requests":2}}""",
            ),
        )
        assertNotNull(decoded)
        val usage = decoded!!.usage
        assertNotNull(usage)
        assertEquals(10L, usage!!.inputTokens)
        assertEquals(3L, usage.outputTokens)
        assertEquals(7L, usage.cacheReadTokens)
        assertEquals(4L, usage.cacheWriteTokens)
        assertEquals(2L, usage.reasoningTokens)
        assertEquals(5L, usage.ttftMs)
        assertEquals(50L, usage.durationMs)
        assertEquals(0.25, usage.cost!!, 0.0)
        assertEquals(2L, usage.premiumRequests)
        val call = decoded.toolCalls.single()
        assertEquals("c1", call.id)
        assertEquals("bash", call.name)
        assertEquals("""{"cmd":"ls"}""", call.arguments.toString())
        // The DTO usage folds into the VM's accumulation shape.
        val folded = usage.toAssistantUsage()
        assertEquals(4L, folded.cacheWriteTokens)
        assertEquals(2L, folded.premiumRequests)
    }

    @Test
    fun decodeAssistantMessageIgnoresCamelCaseUsageKeys() {
        // CamelCase spellings are not accepted (legacy fallbacks
        // removed): the generated wire shape is snake_case, and
        // unknown camelCase keys are ignored by the DTO decoder.
        val decoded = decodeAssistantMessage(
            obj(
                """{"type":"assistant.message","session_id":"s1","seq":7,"ts":100,"turn_id":"t1",""" +
                    """"text":"hi","usage":{"inputTokens":10,"cacheReadTokens":7,"ttftMs":5,""" +
                    """"durationMs":9,"premiumRequests":2}}""",
            ),
        )
        assertNotNull(decoded)
        assertNull(decoded!!.usage?.inputTokens)
        assertNull(decoded.usage?.cacheReadTokens)
        assertNull(decoded.usage?.ttftMs)
        assertNull(decoded.usage?.durationMs)
        assertNull(decoded.usage?.premiumRequests)
        // Snake_case wins where both spellings are present.
        val both = decodeAssistantMessage(
            obj(
                """{"type":"assistant.message","session_id":"s1","seq":7,"ts":100,"turn_id":"t1",""" +
                    """"text":"hi","usage":{"ttft_ms":1,"ttftMs":2}}""",
            ),
        )
        assertEquals(1L, both!!.usage?.ttftMs)
    }

    @Test
    fun decodeAssistantMessageRejectsMalformedFramesWithoutFlatFallback() {
        // Missing required DTO fields: the flat text/usage/model
        // spellings must not reconstruct the event (callers drop it).
        assertNull(decodeAssistantMessage(obj("""{"type":"assistant.message","text":"hi","model":"m"}""")))
        // Wrong-typed required field.
        assertNull(
            decodeAssistantMessage(
                obj("""{"type":"assistant.message","session_id":"s1","seq":"not-a-number","ts":100,"turn_id":"t1","text":"hi"}"""),
            ),
        )
        // Wrong-typed nested usage field.
        assertNull(
            decodeAssistantMessage(
                obj(
                    """{"type":"assistant.message","session_id":"s1","seq":7,"ts":100,"turn_id":"t1",""" +
                        """"text":"hi","usage":{"cost":"free"}}""",
                ),
            ),
        )
        // Legacy nested data.* shape is gone.
        assertNull(
            decodeAssistantMessage(
                obj("""{"type":"assistant.message","data":{"session_id":"s1","seq":7,"ts":100,"turn_id":"t1","text":"hi"}}"""),
            ),
        )
        // Tool call missing its required arguments fails the frame.
        assertNull(
            decodeAssistantMessage(
                obj(
                    """{"type":"assistant.message","session_id":"s1","seq":7,"ts":100,"turn_id":"t1",""" +
                        """"text":"hi","tool_calls":[{"id":"c1","name":"bash"}]}""",
                ),
            ),
        )
    }

    @Test
    fun eventTimestampReadsTopLevelOnlyAndIgnoresNonPositive() {
        assertEquals(123L, eventTimestamp(obj("""{"ts":123}""")))
        // Legacy nested data.ts shape is gone.
        assertNull(eventTimestamp(obj("""{"ts":0,"data":{"ts":77}}""")))
        assertNull(eventTimestamp(obj("""{"ts":-5}""")))
    }

    @Test
    fun bridgeOverflowMarkersAreStrippedOnce() {
        val events = listOf(
            obj("""{"type":"turn.started"}"""),
            obj("""{"type":"bridge.overflow"}"""),
        )
        val (live, overflow) = stripBridgeOverflowMarkers(events)
        assertEquals(1, live.size)
        assertTrue(overflow)
        val (same, none) = stripBridgeOverflowMarkers(listOf(events[0]))
        assertEquals(1, same.size)
        assertFalse(none)
    }

    @Test
    fun batchDecoderCoalescesDeltasAndDispatchesInOrder() {
        val deltas = mutableListOf<String>()
        val reasoning = mutableListOf<String>()
        val applied = mutableListOf<String>()
        val decoder = ProtocolEventDecoder(
            canAcceptDelta = { true },
            appendDelta = { deltas += it },
            appendReasoning = { reasoning += it },
            isStaleBatch = { _, _ -> false },
            applyEvent = { event -> applied += event["type"].toString(); true },
        )
        val accepted = decoder.applyEvents(
            listOf(
                obj("""{"type":"assistant.delta","text":"hel"}"""),
                obj("""{"type":"assistant.delta","text":"lo"}"""),
                obj("""{"type":"assistant.reasoning_delta","text":"why"}"""),
                obj("""{"type":"turn.started"}"""),
            ),
            batchEpoch = 1,
        )
        assertTrue(accepted)
        assertEquals(listOf("hello"), deltas)
        assertEquals(listOf("why"), reasoning)
        assertEquals(listOf("\"turn.started\""), applied)
    }

    @Test
    fun batchDecoderCoalescesReasoningRunsAndFlushesInOrder() {
        val order = mutableListOf<String>()
        val decoder = ProtocolEventDecoder(
            canAcceptDelta = { true },
            appendDelta = { order += "delta:$it" },
            appendReasoning = { order += "reasoning:$it" },
            isStaleBatch = { _, _ -> false },
            applyEvent = { event -> order += "applied:${event["type"]}"; true },
        )
        val accepted = decoder.applyEvents(
            listOf(
                obj("""{"type":"assistant.reasoning_delta","text":"a"}"""),
                obj("""{"type":"assistant.reasoning_delta","text":"b"}"""),
                obj("""{"type":"assistant.delta","text":"x"}"""),
                obj("""{"type":"assistant.reasoning_delta","text":"c"}"""),
                obj("""{"type":"assistant.reasoning_delta","text":"d"}"""),
                obj("""{"type":"turn.started"}"""),
            ),
            batchEpoch = 1,
        )
        assertTrue(accepted)
        assertEquals(
            listOf("reasoning:ab", "delta:x", "reasoning:cd", "applied:\"turn.started\""),
            order,
        )
    }

    @Test
    fun batchDecoderRejectedReasoningStillFlushesPendingText() {
        val deltas = mutableListOf<String>()
        val reasoning = mutableListOf<String>()
        val decoder = ProtocolEventDecoder(
            canAcceptDelta = { event -> event["type"].toString() != "\"assistant.reasoning_delta\"" },
            appendDelta = { deltas += it },
            appendReasoning = { reasoning += it },
            isStaleBatch = { _, _ -> false },
            applyEvent = { true },
        )
        val accepted = decoder.applyEvents(
            listOf(
                obj("""{"type":"assistant.delta","text":"hi"}"""),
                obj("""{"type":"assistant.reasoning_delta","text":"no"}"""),
                obj("""{"type":"assistant.delta","text":"yo"}"""),
            ),
            batchEpoch = 1,
        )
        assertTrue(accepted)
        assertEquals(listOf("hi", "yo"), deltas)
        assertTrue(reasoning.isEmpty())
    }

    @Test
    fun batchDecoderDropsStaleBatchNonDeltaEvents() {
        val applied = mutableListOf<String>()
        val decoder = ProtocolEventDecoder(
            canAcceptDelta = { true },
            appendDelta = {},
            appendReasoning = {},
            isStaleBatch = { _, _ -> true },
            applyEvent = { event -> applied += event["type"].toString(); true },
        )
        val accepted = decoder.applyEvents(
            listOf(obj("""{"type":"approval.requested","session_id":"s1"}""")),
            batchEpoch = 0,
        )
        assertFalse(accepted)
        assertTrue(applied.isEmpty())
    }

    @Test
    fun eventContextUpdateReadsTopLevelContext() {
        assertEquals(
            0 to 500L,
            eventContextUpdate(obj("""{"type":"assistant.message","context":{"percent":0,"used_tokens":500,"window":128000}}""")),
        )
        // Legacy nested data.context shape is gone.
        assertNull(
            eventContextUpdate(obj("""{"type":"assistant.message","data":{"context":{"percent":3,"used_tokens":999}}}""")),
        )
        assertEquals(
            5 to null,
            eventContextUpdate(obj("""{"type":"assistant.message","context":{"percent":5}}""")),
        )
    }

    @Test
    fun eventContextUpdateRecomputesPercentFromWindowAndIgnoresAbsentContext() {
        // Engine percent absent but window present: integer math
        // (500*100/128000 truncates to 0, tokens still reported).
        assertEquals(
            0 to 500L,
            eventContextUpdate(obj("""{"context":{"used_tokens":500,"window":128000}}""")),
        )
        // Window-less context: percent stays null (unknown).
        assertEquals(
            null to 500L,
            eventContextUpdate(obj("""{"context":{"used_tokens":500}}""")),
        )
        assertNull(eventContextUpdate(obj("""{"type":"turn.finished"}""")))
    }

    @Test
    fun sessionStatusStaleRequiresActiveMatchAndNotRunning() {
        val stale = SessionStatusResult(active = true, matched = true, running = false)
        assertTrue(sessionStatusConfirmsStale(stale))
        assertFalse(sessionStatusConfirmsStale(stale.copy(running = true)))
        assertFalse(sessionStatusConfirmsStale(stale.copy(matched = false)))
        assertFalse(sessionStatusConfirmsStale(null))
    }
    @Test
    fun decodeAssistantMessageReadsGeneratedFieldsAndToleratesExtras() {
        val decoded = decodeAssistantMessage(
            obj(
                """{"type":"assistant.message","session_id":"s1","seq":7,"ts":100,"turn_id":"t1",""" +
                    """"text":"hi","reasoning":"think","model":"gpt-x",""" +
                    """"tool_calls":[{"id":"c1","name":"bash","arguments":{"cmd":"ls"}}],""" +
                    """"usage":{"input_tokens":10,"output_tokens":3,"cache_read_tokens":7,""" +
                    """"cache_write_tokens":4,"duration_ms":50,"cost":0.25,"premium_requests":2},""" +
                    """"unknown_future_field":true}""",
            ),
        )
        assertNotNull(decoded)
        assertEquals("gpt-x", decoded!!.model)
        assertEquals("hi", decoded.text)
        assertEquals(7L, decoded.seq)
        assertEquals(50L, decoded.usage?.durationMs)
        assertEquals("c1", decoded.toolCalls.single().id)
        assertEquals("bash", decoded.toolCalls.single().name)
        // Malformed frames fail DTO decoding (callers drop them).
        assertNull(decodeAssistantMessage(obj("""{"type":"assistant.message","text":"hi"}""")))
    }

    @Test
    fun decodeToolResultReadsDurationAndToleratesExtras() {
        val decoded = decodeToolResult(
            obj(
                """{"type":"tool.result","session_id":"s1","seq":9,"ts":200,"call_id":"c1",""" +
                    """"ok":true,"content":"done","duration_ms":1234,"future_field":1}""",
            ),
        )
        assertNotNull(decoded)
        assertEquals(1234L, decoded!!.durationMs)
        assertTrue(decoded.ok)
        assertEquals("done", decoded.content)
        assertNull(decodeToolResult(obj("""{"type":"tool.result","ok":true}""")))
    }

    @Test
    fun decodeToolResultMapsErrorAndRejectsMalformedFrames() {
        val failed = decodeToolResult(
            obj(
                """{"type":"tool.result","session_id":"s1","seq":9,"ts":200,"call_id":"c1",""" +
                    """"ok":false,"error":{"code":"Internal","message":"boom"},"truncated":true}""",
            ),
        )
        assertNotNull(failed)
        assertFalse(failed!!.ok)
        assertTrue(failed.truncated)
        assertEquals(ErrorCode.Internal, failed.error?.code)
        assertEquals("boom", failed.error?.message)
        // Missing/wrong-typed required fields fail decoding; the
        // caller drops the event instead of reading flat fields.
        assertNull(
            decodeToolResult(
                obj("""{"type":"tool.result","session_id":"s1","seq":9,"ts":200,"call_id":"c1"}"""),
            ),
        )
        assertNull(
            decodeToolResult(
                obj("""{"type":"tool.result","session_id":"s1","seq":9,"ts":200,"call_id":"c1","ok":"not-a-bool"}"""),
            ),
        )
    }

    @Test
    fun usageTotalTokensSumsEngineTotalFieldsOnly() {
        assertEquals(
            24L,
            usageTotalTokens(
                AssistantUsage(
                    inputTokens = 10, outputTokens = 3, cacheReadTokens = 7,
                    cacheWriteTokens = 4, reasoningTokens = 99,
                ),
            ),
        )
        assertEquals(3L, usageTotalTokens(AssistantUsage(outputTokens = 3)))
        assertNull(usageTotalTokens(AssistantUsage()))
        assertNull(usageTotalTokens(AssistantUsage(reasoningTokens = 5)))
    }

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
        assertNull(stats.cacheWriteTokens)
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
                cacheWriteTokens = 4, reasoningTokens = 5, durationMs = 50,
                cost = 0.25, premiumRequests = 2,
            ),
            toolCallCount = 2,
        )
        assertEquals(1L, first.assistantMessages)
        assertEquals(2L, first.toolCalls)
        assertEquals(10L, first.tokensIn)
        assertEquals(3L, first.tokensOut)
        assertEquals(7L, first.cacheReadTokens)
        assertEquals(4L, first.cacheWriteTokens)
        assertEquals(5L, first.reasoningTokens)
        // totalTokens = in+out+cache-read+cache-write (no reasoning).
        assertEquals(24L, first.totalTokens)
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
        assertEquals(31L, second.totalTokens)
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
    fun contextUpdateReadsDtoContext() {
        // Engine percent absent: recomputed from used/window.
        assertEquals(
            0 to 500L,
            contextUpdate(ContextUsage(usedTokens = 500L, window = 128_000L, percent = null)),
        )
        assertEquals(
            5 to 500L,
            contextUpdate(ContextUsage(usedTokens = 500L, window = 128_000L, percent = 5)),
        )
        assertNull(contextUpdate(null))
    }

}
