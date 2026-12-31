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
    fun durableSeqOnlyForFiveWatermarkedKinds() {
        val durable = listOf(
            AgentEvent.AssistantMessage("s1", 7, 100, "t1", "hi") to 7L,
            AgentEvent.UserMessage("s1", 6, 90, "t1", "ask") to 6L,
            AgentEvent.ToolResult("s1", 9, 200, "c1", ok = true) to 9L,
            AgentEvent.TurnFinished("s1", 10, 210, "t1", TurnStatus.Completed) to 10L,
            AgentEvent.ContextCompacted("s1", 12, 230, compactedUntilSeq = 8) to 12L,
        )
        durable.forEach { (event, seq) -> assertEquals(seq, event.durableSeqOrNull()) }
        val ephemeral = listOf(
            AgentEvent.TurnStarted("s1", "t1"),
            AgentEvent.AssistantDelta("s1", "t1", "hi"),
            AgentEvent.AssistantReasoningDelta("s1", "t1", "why"),
            AgentEvent.ToolStarted("s1", "c1", "bash"),
            AgentEvent.ToolUpdate("s1", "c1", "chunk"),
            AgentEvent.ToolArgumentsDelta("s1", "t1", argumentsDelta = """{"a":"""),
            AgentEvent.ApprovalRequested("r1", "s1", "c1", "bash", "run", tier = ApprovalTier.Routine),
            AgentEvent.AskRequested("r2", "s1", "c2", emptyList()),
            AgentEvent.SessionRenamed("s1", 11, 220, "New"),
            AgentEvent.TtsrInjection("s1", 13, 240, "t1", listOf("probe-check")),
            AgentEvent.ContextMasked("s1", 14, 250, 8),
            AgentEvent.SessionRewound("s1", targetSeq = 5),
            AgentEvent.BridgeOverflow(dropped = 3, ts = 123),
        )
        ephemeral.forEach { assertNull(it.durableSeqOrNull()) }
        assertTrue(looksDurablePayload("""{"type":"tool.result"}"""))
        assertFalse(looksDurablePayload("""{"type":"turn.started"}"""))
    }

    @Test
    fun contextMaskedDecodesEphemerallyWithoutWatermarkOrGap() {
        val raw = obj(
            """{"type":"session.context_masked","session_id":"s1","seq":14,"ts":250,""" +
                """"masked_until_seq":8,"masked_results":[{"call_id":"c1",""" +
                """"artifact_ref":"artifact://7","original_bytes":120}]}""",
        )
        val event = decodeAgentEvent(raw)
        assertNotNull(event)
        assertTrue(event is AgentEvent.ContextMasked)
        assertEquals("s1", event!!.sessionIdOrNull())
        // Journaled row occupies a seq but is not a watermark source: the
        // watermark stays put and no gap is flagged (no session.open resync).
        assertNull(event.durableSeqOrNull())
        assertFalse(looksDurablePayload(raw.toString()))
        val applied = mutableListOf<AgentEvent>()
        val decoder = ProtocolEventDecoder(
            canAcceptDelta = { true },
            appendDelta = {},
            appendReasoning = {},
            isStaleBatch = { _, _ -> false },
            applyEvent = { applied += it; true },
        )
        assertTrue(decoder.applyEvents(listOf(raw), batchEpoch = 1))
        assertEquals(1, applied.size)
        assertTrue(applied[0] is AgentEvent.ContextMasked)
    }

    @Test
    fun malformedAskRequestsCancellationThroughCallback() {
        val cancelled = mutableListOf<Pair<String, String?>>()
        var stale = false
        val decoder = ProtocolEventDecoder(
            canAcceptDelta = { true },
            appendDelta = {},
            appendReasoning = {},
            isStaleBatch = { _, _ -> stale },
            applyEvent = { true },
            onMalformedAsk = { requestId, sessionId -> cancelled += requestId to sessionId },
        )
        val malformedWithId = obj(
            """{"type":"ask.requested","request_id":"r1","session_id":"s1","call_id":"c",""" +
                """"questions":[{"id":5,"question":"Q?"}]}""",
        )
        val malformedWithoutId = obj("""{"type":"ask.requested","session_id":"s1","questions":[]}""")
        assertFalse(decoder.applyEvents(listOf(malformedWithId, malformedWithoutId), batchEpoch = 1))
        assertEquals(listOf("r1" to "s1"), cancelled)

        stale = true
        cancelled.clear()
        decoder.applyEvents(listOf(malformedWithId), batchEpoch = 1)
        assertTrue(cancelled.isEmpty())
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
    fun decodeAgentEventCoversEveryGeneratedVariant() {
        val variants = listOf(
            """{"type":"turn.started","session_id":"s1","turn_id":"t1"}""" to AgentEvent.TurnStarted::class,
            """{"type":"assistant.delta","session_id":"s1","turn_id":"t1","text":"hi"}""" to AgentEvent.AssistantDelta::class,
            """{"type":"assistant.reasoning_delta","session_id":"s1","turn_id":"t1","text":"why"}""" to AgentEvent.AssistantReasoningDelta::class,
            """{"type":"assistant.message","session_id":"s1","seq":7,"ts":100,"turn_id":"t1","text":"hi"}""" to AgentEvent.AssistantMessage::class,
            """{"type":"user.message","session_id":"s1","seq":6,"ts":90,"turn_id":"t1","text":"ask"}""" to AgentEvent.UserMessage::class,
            """{"type":"tool.started","session_id":"s1","call_id":"c1","name":"bash"}""" to AgentEvent.ToolStarted::class,
            """{"type":"tool.update","session_id":"s1","call_id":"c1","text":"chunk"}""" to AgentEvent.ToolUpdate::class,
            """{"type":"tool.arguments_delta","session_id":"s1","turn_id":"t1","arguments_delta":"{\"cmd\":"}""" to AgentEvent.ToolArgumentsDelta::class,
            """{"type":"tool.result","session_id":"s1","seq":9,"ts":200,"call_id":"c1","ok":true}""" to AgentEvent.ToolResult::class,
            """{"type":"approval.requested","request_id":"r1","session_id":"s1","call_id":"c1",""" +
                """"tool":"bash","summary":"run","tier":"routine"}""" to AgentEvent.ApprovalRequested::class,
            """{"type":"ask.requested","request_id":"r2","session_id":"s1","call_id":"c2","questions":[]}""" to AgentEvent.AskRequested::class,
            """{"type":"turn.finished","session_id":"s1","seq":10,"ts":210,"turn_id":"t1","status":"completed"}""" to AgentEvent.TurnFinished::class,
            """{"type":"session.renamed","session_id":"s1","seq":11,"ts":220,"title":"New"}""" to AgentEvent.SessionRenamed::class,
            """{"type":"session.rewound","session_id":"s1","target_seq":5}""" to AgentEvent.SessionRewound::class,
            """{"type":"session.compacted","session_id":"s1","seq":12,"ts":230,"compacted_until_seq":8}""" to AgentEvent.ContextCompacted::class,
            """{"type":"session.context_masked","session_id":"s1","seq":14,"ts":250,"masked_until_seq":8,""" +
                """"masked_results":[{"call_id":"c1","artifact_ref":"artifact://7","original_bytes":120}]}""" to AgentEvent.ContextMasked::class,
            """{"type":"ttsr_injection","session_id":"s1","seq":13,"ts":240,"turn_id":"t1","rules":["probe-check"]}""" to AgentEvent.TtsrInjection::class,
            """{"type":"ttsr_injection","session_id":"s1","seq":13,"ts":240,"turn_id":"t1"}""" to AgentEvent.TtsrInjection::class,
            """{"type":"bridge.overflow","dropped":3,"ts":123}""" to AgentEvent.BridgeOverflow::class,
        )
        for ((raw, expected) in variants) {
            val decoded = decodeAgentEvent(obj(raw))
            assertNotNull(raw, decoded)
            assertEquals(raw, expected, decoded!!::class)
        }
        // Unknown discriminator is dropped; the overflow marker is a
        // generated session-less event and decodes strictly.
        assertNull(decodeAgentEvent(obj("""{"type":"future.kind"}""")))
        val overflow = decodeAgentEvent(obj("""{"type":"bridge.overflow","dropped":3,"ts":123}"""))
        assertNotNull(overflow)
        val bridge = overflow as AgentEvent.BridgeOverflow
        assertEquals(3L, bridge.dropped)
        assertEquals(123L, bridge.ts)
        // A fieldless overflow marker fails strict decode (fields required).
        assertNull(decodeAgentEvent(obj("""{"type":"bridge.overflow"}""")))
    }

    @Test
    fun decodeAgentEventDecodesTypedFieldsAndToleratesExtras() {
        val user = decodeAgentEvent(
            obj(
                """{"type":"user.message","session_id":"s1","seq":6,"ts":90,"turn_id":"t1",""" +
                    """"text":"look","prompt_id":"p1","attachments":[{"kind":"image","mime":"image/png",""" +
                    """"name":"a.png","data_base64":"aGVsbG8="}],"future":true}""",
            ),
        ) as AgentEvent.UserMessage
        assertEquals("p1", user.promptId)
        assertEquals(1, user.attachments.size)
        assertEquals("a.png", user.attachments.single().name)

        val started = decodeAgentEvent(
            obj(
                """{"type":"tool.started","session_id":"s1","call_id":"c1","name":"bash",""" +
                    """"arguments":{"cmd":"ls"},"args_summary":"ls","ts":123,"extra":1}""",
            ),
        ) as AgentEvent.ToolStarted
        assertEquals("c1", started.callId)
        assertEquals("ls", started.argsSummary)
        assertEquals(123L, started.ts)

        val finished = decodeAgentEvent(
            obj(
                """{"type":"turn.finished","session_id":"s1","seq":10,"ts":210,"turn_id":"t1",""" +
                    """"status":"failed","error":{"code":"RateLimited","message":"slow","retry_after_ms":500}}""",
            ),
        ) as AgentEvent.TurnFinished
        assertEquals(TurnStatus.Failed, finished.status)
        assertEquals(ErrorCode.RateLimited, finished.error?.code)
        assertEquals(500L, finished.error?.retryAfterMs)

        val ask = decodeAgentEvent(
            obj(
                """{"type":"ask.requested","request_id":"r1","session_id":"s1","call_id":"c1",""" +
                    """"questions":[{"id":"q1","question":"Q?","hint":"Pick","options":[{"label":"x"}],""" +
                    """"recommended":0,"multi":true}],"ts":55}""",
            ),
        ) as AgentEvent.AskRequested
        assertEquals("Pick", ask.questions.single().hint)
        assertEquals(0L, ask.questions.single().recommended)
        assertTrue(ask.questions.single().multi)
        assertEquals(55L, ask.ts)
    }

    @Test
    fun decodeAgentEventRejectsMalformedAndLegacyFrames() {
        // Missing required DTO fields: flat text/usage/model must not
        // reconstruct the event (callers drop it).
        assertNull(decodeAgentEvent(obj("""{"type":"assistant.message","text":"hi","model":"m"}""")))
        // Wrong-typed required field.
        assertNull(
            decodeAgentEvent(
                obj("""{"type":"assistant.message","session_id":"s1","seq":"not-a-number","ts":100,"turn_id":"t1","text":"hi"}"""),
            ),
        )
        // Wrong-typed nested usage field.
        assertNull(
            decodeAgentEvent(
                obj(
                    """{"type":"assistant.message","session_id":"s1","seq":7,"ts":100,"turn_id":"t1",""" +
                        """"text":"hi","usage":{"cost":"free"}}""",
                ),
            ),
        )
        // Legacy nested data.* shape is gone.
        assertNull(
            decodeAgentEvent(
                obj("""{"type":"assistant.message","data":{"session_id":"s1","seq":7,"ts":100,"turn_id":"t1","text":"hi"}}"""),
            ),
        )
        // Tool call missing its required arguments fails the frame.
        assertNull(
            decodeAgentEvent(
                obj(
                    """{"type":"assistant.message","session_id":"s1","seq":7,"ts":100,"turn_id":"t1",""" +
                        """"text":"hi","tool_calls":[{"id":"c1","name":"bash"}]}""",
                ),
            ),
        )
        assertNull(
            decodeAgentEvent(
                obj("""{"type":"tool.result","session_id":"s1","seq":9,"ts":200,"call_id":"c1","ok":"not-a-bool"}"""),
            ),
        )
        // Unknown event type is rejected, not partially applied.
        assertNull(decodeAgentEvent(obj("""{"type":"unknown.future","session_id":"s1","seq":1}""")))
    }

    @Test
    fun decodeAgentEventDecodesAssistantMessageUsageAndToolCalls() {
        val decoded = decodeAgentEvent(
            obj(
                """{"type":"assistant.message","session_id":"s1","seq":7,"ts":100,"turn_id":"t1",""" +
                    """"text":"hi","reasoning":"think","model":"gpt-x",""" +
                    """"tool_calls":[{"id":"c1","name":"bash","arguments":{"cmd":"ls"}}],""" +
                    """"usage":{"input_tokens":10,"output_tokens":3,"cache_read_tokens":7,""" +
                    """"cache_write_tokens":4,"reasoning_tokens":2,"ttft_ms":5,"duration_ms":50,""" +
                    """"generation_ms":40,"cost":0.25,"premium_requests":2}}""",
            ),
        ) as AgentEvent.AssistantMessage
        val usage = decoded.usage
        assertNotNull(usage)
        assertEquals(10L, usage!!.inputTokens)
        assertEquals(3L, usage.outputTokens)
        assertEquals(7L, usage.cacheReadTokens)
        assertEquals(2L, usage.reasoningTokens)
        assertEquals(5L, usage.ttftMs)
        assertEquals(50L, usage.durationMs)
        assertEquals(40L, usage.generationMs)
        assertEquals(0.25, usage.cost!!, 0.0)
        assertEquals(2L, usage.premiumRequests)
        val call = decoded.toolCalls.single()
        assertEquals("c1", call.id)
        assertEquals("bash", call.name)
        assertEquals("""{"cmd":"ls"}""", call.arguments.toString())
        // The DTO usage folds into the VM's accumulation shape; the
        // legacy cache-write carrier never enters the totals (cache
        // writes are folded into input upstream).
        val folded = usage.toAssistantUsage()
        assertEquals(20L, usageTotalTokens(folded))
        assertEquals(40L, folded.generationMs)
        assertEquals(2L, folded.premiumRequests)
    }

    @Test
    fun decodeAssistantMessageIgnoresCamelCaseUsageKeys() {
        // CamelCase spellings are not accepted (legacy fallbacks
        // removed): the generated wire shape is snake_case, and
        // unknown camelCase keys are ignored by the DTO decoder.
        val decoded = decodeAgentEvent(
            obj(
                """{"type":"assistant.message","session_id":"s1","seq":7,"ts":100,"turn_id":"t1",""" +
                    """"text":"hi","usage":{"inputTokens":10,"cacheReadTokens":7,"ttftMs":5,""" +
                    """"durationMs":9,"premiumRequests":2}}""",
            ),
        ) as AgentEvent.AssistantMessage
        assertNull(decoded.usage?.inputTokens)
        assertNull(decoded.usage?.cacheReadTokens)
        assertNull(decoded.usage?.ttftMs)
        assertNull(decoded.usage?.durationMs)
        assertNull(decoded.usage?.premiumRequests)
        // Snake_case wins where both spellings are present.
        val both = decodeAgentEvent(
            obj(
                """{"type":"assistant.message","session_id":"s1","seq":7,"ts":100,"turn_id":"t1",""" +
                    """"text":"hi","usage":{"ttft_ms":1,"ttftMs":2}}""",
            ),
        ) as AgentEvent.AssistantMessage
        assertEquals(1L, both.usage?.ttftMs)
    }

    @Test
    fun decodeToolResultReadsDurationErrorAndToleratesExtras() {
        val decoded = decodeAgentEvent(
            obj(
                """{"type":"tool.result","session_id":"s1","seq":9,"ts":200,"call_id":"c1",""" +
                    """"ok":true,"content":"done","duration_ms":1234,"future_field":1}""",
            ),
        ) as AgentEvent.ToolResult
        assertEquals(1234L, decoded.durationMs)
        assertTrue(decoded.ok)
        assertEquals("done", decoded.content)

        val failed = decodeAgentEvent(
            obj(
                """{"type":"tool.result","session_id":"s1","seq":9,"ts":200,"call_id":"c1",""" +
                    """"ok":false,"error":{"code":"Internal","message":"boom"},"truncated":true}""",
            ),
        ) as AgentEvent.ToolResult
        assertFalse(failed.ok)
        assertTrue(failed.truncated)
        assertEquals(ErrorCode.Internal, failed.error?.code)
        assertEquals("boom", failed.error?.message)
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
    fun durableBridgeOverflowIsDetected() {
        // durable_dropped > 0 must trigger the immediate
        // resync path; ordinary-only and fieldless markers must not.
        assertTrue(
            hasDurableBridgeOverflow(
                listOf(obj("""{"type":"bridge.overflow","dropped":3,"ts":1,"durable_dropped":2}"""))
            )
        )
        assertFalse(
            hasDurableBridgeOverflow(
                listOf(obj("""{"type":"bridge.overflow","dropped":3,"ts":1,"durable_dropped":0}"""))
            )
        )
        assertFalse(
            hasDurableBridgeOverflow(listOf(obj("""{"type":"bridge.overflow","dropped":3,"ts":1}""")))
        )
        assertFalse(hasDurableBridgeOverflow(listOf(obj("""{"type":"turn.started"}"""))))
        assertFalse(hasDurableBridgeOverflow(emptyList()))
    }

    @Test
    fun durableRawSniffMatchesWatermarkSet() {
        // The fence sniff must classify exactly the five
        // watermarked kinds plus the overflow marker as durable.
        val durableTypes = listOf(
            "assistant.message",
            "tool.result",
            "turn.finished",
            "user.message",
            "session.compacted",
            "bridge.overflow",
        )
        for (type in durableTypes) {
            assertTrue(type, isDurableOrOverflowRaw(obj("""{"type":"$type"}""")))
        }
        val ephemeralTypes = listOf(
            "assistant.delta",
            "assistant.reasoning_delta",
            "turn.started",
            "tool.started",
            "tool.update",
            "session.renamed",
            "session.rewound",
            "session.context_masked",
            "ttsr_injection",
            "approval.requested",
            "ask.requested",
            "future.kind",
        )
        for (type in ephemeralTypes) {
            assertFalse(type, isDurableOrOverflowRaw(obj("""{"type":"$type"}""")))
        }
        assertFalse(isDurableOrOverflowRaw(obj("""{}""")))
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
            applyEvent = { event ->
                applied += event::class.simpleName.orEmpty()
                true
            },
        )
        val accepted = decoder.applyEvents(
            listOf(
                obj("""{"type":"assistant.delta","session_id":"s1","turn_id":"t1","text":"hel"}"""),
                obj("""{"type":"assistant.delta","session_id":"s1","turn_id":"t1","text":"lo"}"""),
                obj("""{"type":"assistant.reasoning_delta","session_id":"s1","turn_id":"t1","text":"why"}"""),
                obj("""{"type":"turn.started","session_id":"s1","turn_id":"t1"}"""),
            ),
            batchEpoch = 1,
        )
        assertTrue(accepted)
        assertEquals(listOf("hello"), deltas)
        assertEquals(listOf("why"), reasoning)
        assertEquals(listOf("TurnStarted"), applied)
    }

    @Test
    fun batchDecoderCoalescesReasoningRunsAndFlushesInOrder() {
        val order = mutableListOf<String>()
        val decoder = ProtocolEventDecoder(
            canAcceptDelta = { true },
            appendDelta = { order += "delta:$it" },
            appendReasoning = { order += "reasoning:$it" },
            isStaleBatch = { _, _ -> false },
            applyEvent = { event ->
                order += "applied:${event::class.simpleName}"
                true
            },
        )
        val accepted = decoder.applyEvents(
            listOf(
                obj("""{"type":"assistant.reasoning_delta","session_id":"s1","turn_id":"t1","text":"a"}"""),
                obj("""{"type":"assistant.reasoning_delta","session_id":"s1","turn_id":"t1","text":"b"}"""),
                obj("""{"type":"assistant.delta","session_id":"s1","turn_id":"t1","text":"x"}"""),
                obj("""{"type":"assistant.reasoning_delta","session_id":"s1","turn_id":"t1","text":"c"}"""),
                obj("""{"type":"assistant.reasoning_delta","session_id":"s1","turn_id":"t1","text":"d"}"""),
                obj("""{"type":"turn.started","session_id":"s1","turn_id":"t1"}"""),
            ),
            batchEpoch = 1,
        )
        assertTrue(accepted)
        assertEquals(
            listOf("reasoning:ab", "delta:x", "reasoning:cd", "applied:TurnStarted"),
            order,
        )
    }

    @Test
    fun batchDecoderRejectedReasoningStillFlushesPendingText() {
        val deltas = mutableListOf<String>()
        val reasoning = mutableListOf<String>()
        val decoder = ProtocolEventDecoder(
            canAcceptDelta = { sessionId -> sessionId == "s1" },
            appendDelta = { deltas += it },
            appendReasoning = { reasoning += it },
            isStaleBatch = { _, _ -> false },
            applyEvent = { true },
        )
        val accepted = decoder.applyEvents(
            listOf(
                obj("""{"type":"assistant.delta","session_id":"s1","turn_id":"t1","text":"hi"}"""),
                obj("""{"type":"assistant.reasoning_delta","session_id":"s2","turn_id":"t1","text":"no"}"""),
                obj("""{"type":"assistant.delta","session_id":"s1","turn_id":"t1","text":"yo"}"""),
            ),
            batchEpoch = 1,
        )
        assertTrue(accepted)
        assertEquals(listOf("hi", "yo"), deltas)
        assertTrue(reasoning.isEmpty())
    }

    @Test
    fun batchDecoderDropsMalformedAndUnknownEventsWithoutLiveness() {
        val applied = mutableListOf<String>()
        val decoder = ProtocolEventDecoder(
            canAcceptDelta = { true },
            appendDelta = {},
            appendReasoning = {},
            isStaleBatch = { _, _ -> false },
            applyEvent = { event ->
                applied += event::class.simpleName.orEmpty()
                true
            },
        )
        val accepted = decoder.applyEvents(
            listOf(
                obj("""{"type":"assistant.delta","session_id":"s1"}"""),
                obj("""{"type":"unknown.future","session_id":"s1"}"""),
                obj("""{"type":"bridge.overflow"}"""),
            ),
            batchEpoch = 1,
        )
        assertFalse(accepted)
        assertTrue(applied.isEmpty())
    }

    @Test
    fun batchDecoderDropsStaleBatchNonDeltaEvents() {
        val applied = mutableListOf<String>()
        var seenStaleSession: String? = null
        val decoder = ProtocolEventDecoder(
            canAcceptDelta = { true },
            appendDelta = {},
            appendReasoning = {},
            isStaleBatch = { _, sessionId ->
                seenStaleSession = sessionId
                true
            },
            applyEvent = { event ->
                applied += event::class.simpleName.orEmpty()
                true
            },
        )
        val accepted = decoder.applyEvents(
            listOf(
                obj(
                    """{"type":"approval.requested","request_id":"r1","session_id":"s1","call_id":"c1",""" +
                        """"tool":"bash","summary":"run","tier":"routine"}""",
                ),
            ),
            batchEpoch = 0,
        )
        assertFalse(accepted)
        assertTrue(applied.isEmpty())
        assertEquals("s1", seenStaleSession)
    }

    @Test
    fun eventContextReadsDtoContextAndRecomputesPercent() {
        assertEquals(
            ContextStateUpdate(0, 500L),
            contextUpdate(ContextUsage(usedTokens = 500L, window = 128_000L, percent = null)),
        )
        assertEquals(
            ContextStateUpdate(0, 500L),
            contextUpdate(ContextUsage(usedTokens = 500L, window = 128_000L, percent = 0)),
        )
        assertEquals(
            ContextStateUpdate(5, 500L),
            contextUpdate(ContextUsage(usedTokens = 500L, window = 128_000L, percent = 5)),
        )
        assertEquals(
            ContextStateUpdate(null, 500L),
            contextUpdate(ContextUsage(usedTokens = 500L, window = null, percent = null)),
        )
        assertNull(contextUpdate(null))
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
    fun usageTotalTokensSumsEngineTotalFieldsOnly() {
        assertEquals(
            20L,
            usageTotalTokens(
                AssistantUsage(
                    inputTokens = 10, outputTokens = 3, cacheReadTokens = 7,
                    reasoningTokens = 99,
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
        assertEquals(10L, second.cacheReadTokens)
        assertEquals(20L, second.totalTokens)
    }
}
