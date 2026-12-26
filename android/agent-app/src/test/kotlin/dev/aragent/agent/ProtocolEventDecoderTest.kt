package dev.aragent.agent

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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
    fun parseToolCallsDecodesStringAndObjectArgsAndSkipsBlankIds() {
        val calls = parseToolCalls(
            obj("""{"tool_calls":[{"id":"c1","name":"bash","arguments":"ls"},{"id":"c2","arguments":{"a":1}},{"id":" ","name":"x"}]}""")["tool_calls"],
        )
        assertEquals("bash", calls["c1"]?.name)
        assertEquals("ls", calls["c1"]?.args)
        assertEquals("tool", calls["c2"]?.name)
        assertEquals("""{"a":1}""", calls["c2"]?.args)
        assertEquals(2, calls.size)
    }

    @Test
    fun parseAssistantUsagePrefersSnakeThenCamel() {
        val usage = parseAssistantUsage(
            obj("""{"input_tokens":10,"ttftMs":42,"premium_requests":3}"""),
        )
        assertEquals(10L, usage?.inputTokens)
        assertEquals(42L, usage?.ttftMs)
        assertEquals(3L, usage?.premiumRequests)
        assertNull(parseAssistantUsage(null))
        assertNull(parseAssistantUsage(obj("""{"x":1}""")["missing"]))
    }

    @Test
    fun eventTimestampReadsNestedDataAndIgnoresNonPositive() {
        assertEquals(123L, eventTimestamp(obj("""{"ts":123}""")))
        assertEquals(77L, eventTimestamp(obj("""{"ts":0,"data":{"ts":77}}""")))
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
    fun eventContextUpdateReadsTopLevelAndNestedContext() {
        assertEquals(
            0 to 500L,
            eventContextUpdate(obj("""{"type":"assistant.message","context":{"percent":0,"used_tokens":500,"window":128000}}""")),
        )
        assertEquals(
            3 to 999L,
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
}
