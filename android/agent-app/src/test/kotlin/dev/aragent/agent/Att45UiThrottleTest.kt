package dev.aragent.agent

import dev.aragent.core.chatui.ChatTimelineItem
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** ATT-45 6.1: fast-turn visual coalescing — batched drain
 *  coalescing, cross-batch visual buffer, exact text/order and
 *  immediate flush before terminal/tool events. */
class Att45UiThrottleTest {

    private fun obj(raw: String): JsonObject = Json.parseToJsonElement(raw).jsonObject

    private class VisualHarness {
        val buffer = VisualDeltaBuffer()
        var flushes = 0
        var timeline: List<ChatTimelineItem> = emptyList()
        var currentId: String? = null

        fun flush() {
            val chunks = buffer.drain()
            if (chunks.isEmpty()) return
            flushes += 1
            val result = applyVisualDeltas(
                timeline = timeline,
                existingId = currentId,
                chunks = chunks,
                fallbackTs = 1L,
                newId = { "msg-$flushes" },
            )
            timeline = result.first
            currentId = result.second
        }

        fun text(): String =
            timeline.filterIsInstance<ChatTimelineItem.Message>().joinToString("") { it.message.text }
    }

    private fun decoderFor(
        harness: VisualHarness,
        onApply: (AgentEvent) -> Unit = {},
    ): ProtocolEventDecoder = ProtocolEventDecoder(
        canAcceptDelta = { true },
        appendDelta = { harness.buffer.appendText(it) },
        appendReasoning = { harness.buffer.appendReasoning(it) },
        isStaleBatch = { _, _ -> false },
        applyEvent = { event ->
            harness.flush()
            onApply(event)
            true
        },
    )

    @Test
    fun fiveThousandTextDeltasCoalesceAcrossBatchesIntoOneVisualFlush() {
        val harness = VisualHarness()
        val decoder = decoderFor(harness)
        val expected = StringBuilder()
        repeat(5) { batch ->
            val events = List(SYNTHETIC_DELTAS_PER_BATCH) { index ->
                val value = (batch * SYNTHETIC_DELTAS_PER_BATCH + index) % 10
                expected.append(value)
                obj(
                    """{"type":"assistant.delta","session_id":"s1","turn_id":"t1",""" +
                        """"text":"$value"}""",
                )
            }
            assertTrue(decoder.applyEvents(events, batchEpoch = 1))
            // No terminal event yet: the visual buffer holds every
            // batch coalesced (no state emission happened).
            assertEquals(0, harness.flushes)
        }
        harness.flush()
        assertEquals(1, harness.flushes)
        assertEquals(expected.toString(), harness.text())
        assertEquals(SYNTHETIC_DELTAS_TOTAL, harness.text().length)
    }

    @Test
    fun terminalEventFlushesPendingVisualDeltasBeforeApply() {
        val harness = VisualHarness()
        var textSeenAtApply = ""
        val decoder = decoderFor(harness) { event ->
            if (event is AgentEvent.TurnFinished) textSeenAtApply = harness.text()
        }
        val accepted = decoder.applyEvents(
            listOf(
                obj("""{"type":"assistant.delta","session_id":"s1","turn_id":"t1","text":"hel"}"""),
                obj("""{"type":"assistant.delta","session_id":"s1","turn_id":"t1","text":"lo"}"""),
                obj(
                    """{"type":"turn.finished","session_id":"s1","seq":10,"ts":210,""" +
                        """"turn_id":"t1","status":"completed"}""",
                ),
            ),
            batchEpoch = 1,
        )
        assertTrue(accepted)
        assertEquals("hello", textSeenAtApply)
        assertEquals(1, harness.flushes)
    }

    @Test
    fun toolUpdatesCoalescePerCallAndFlushOnCallOrKindSwitch() {
        val updates = mutableListOf<AgentEvent.ToolUpdate>()
        val decoder = ProtocolEventDecoder(
            canAcceptDelta = { true },
            appendDelta = {},
            appendReasoning = {},
            isStaleBatch = { _, _ -> false },
            applyEvent = { event ->
                if (event is AgentEvent.ToolUpdate) updates += event
                true
            },
        )
        val accepted = decoder.applyEvents(
            listOf(
                obj("""{"type":"tool.update","session_id":"s1","call_id":"c1","text":"a"}"""),
                obj("""{"type":"tool.update","session_id":"s1","call_id":"c1","text":"b"}"""),
                obj("""{"type":"tool.update","session_id":"s1","call_id":"c2","text":"x"}"""),
                obj("""{"type":"tool.update","session_id":"s1","call_id":"c1","text":"c"}"""),
                obj("""{"type":"turn.started","session_id":"s1","turn_id":"t1"}"""),
            ),
            batchEpoch = 1,
        )
        assertTrue(accepted)
        assertEquals(listOf("c1", "c2", "c1"), updates.map { it.callId })
        assertEquals(listOf("ab", "x", "c"), updates.map { it.text })
    }

    @Test
    fun visualBufferPreservesOrderAndMergesAdjacentRuns() {
        val buffer = VisualDeltaBuffer()
        buffer.appendReasoning("r")
        buffer.appendText("t")
        buffer.appendText("u")
        buffer.appendReasoning("s")
        val chunks = buffer.drain()
        assertEquals(listOf("r", "tu", "s"), chunks.map { it.text })
        assertEquals(
            listOf(VisualDeltaKind.Reasoning, VisualDeltaKind.Text, VisualDeltaKind.Reasoning),
            chunks.map { it.kind },
        )
        val (timeline, _) = applyVisualDeltas(emptyList(), null, chunks, fallbackTs = 1L, newId = { "m" })
        val message = timeline.single() as ChatTimelineItem.Message
        assertEquals("tu", message.message.text)
        assertEquals("rs", message.message.thinking)
    }

    private companion object {
        const val SYNTHETIC_DELTAS_PER_BATCH = 1000
        const val SYNTHETIC_DELTAS_TOTAL = 5000
    }
}
