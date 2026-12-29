package dev.aragent.agent

import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class EventBatchParserTest {

    private fun types(batch: EventBatch): List<String?> =
        batch.events.map { it["type"]?.jsonPrimitive?.content }

    @Test
    fun parsesObjectFormWithHasMore() {
        val batch = parseEventBatch("""{"events":[{"type":"a"},{"type":"b"}],"hasMore":true}""")

        assertEquals(listOf("a", "b"), types(batch))
        assertTrue(batch.hasMore)
    }

    @Test
    fun parseEventBatch_returnsJsonObjects() {
        // Wave 1 G4: one envelope parse yields event JsonObjects directly;
        // escaped characters in payloads survive exactly once (no double
        // escape layer from the old string-list wire format).
        val batch = parseEventBatch(
            """{"events":[{"type":"assistant.delta","data":"a\"b\\c"}],"hasMore":false}""",
        )

        assertEquals(1, batch.events.size)
        assertEquals("assistant.delta", batch.events[0]["type"]?.jsonPrimitive?.content)
        assertEquals("a\"b\\c", batch.events[0]["data"]?.jsonPrimitive?.content)
        assertFalse(batch.hasMore)
    }

    @Test
    fun parsesObjectFormExhaustedAndMissingHasMore() {
        val exhausted = parseEventBatch("""{"events":[],"hasMore":false}""")
        val missing = parseEventBatch("""{"events":[{"type":"a"}]}""")

        assertEquals(emptyList<JsonObject>(), exhausted.events)
        assertFalse(exhausted.hasMore)
        assertEquals(listOf("a"), types(missing))
        assertFalse(missing.hasMore)
    }

    @Test
    fun parsesTransportLostFlag() {
        val lost = parseEventBatch("""{"events":[],"hasMore":false,"transportLost":true}""")

        assertTrue(lost.transportLost)
        val normal = parseEventBatch("""{"events":[],"hasMore":false}""")
        assertFalse(normal.transportLost)
    }

    @Test
    fun durableSeqGapDetectsJump() {
        assertTrue(durableSeqGap(12L, 10L))
        assertFalse(durableSeqGap(11L, 10L))
        assertFalse(durableSeqGap(null, 10L))
        assertFalse(durableSeqGap(5L, -1L))
    }

    @Test
    fun bareArrayPayloadIsEmptyExhaustedBatch() {
        val batch = parseEventBatch("""[{"type":"a"},{"type":"b"}]""")

        assertEquals(emptyList<JsonObject>(), batch.events)
        assertFalse(batch.hasMore)
    }

    @Test
    fun malformedPayloadIsEmptyExhaustedBatch() {
        val batch = parseEventBatch("not json")

        assertEquals(emptyList<JsonObject>(), batch.events)
        assertFalse(batch.hasMore)
    }

    @Test
    fun detectsTransactionTooLargeByMessageAndCause() {
        assertTrue(
            isTransactionTooLarge(RuntimeException("TransactionTooLargeException: buffer full")),
        )
        assertTrue(
            isTransactionTooLarge(
                RuntimeException("binder", IllegalStateException("TransactionTooLarge")),
            ),
        )
        assertFalse(isTransactionTooLarge(RuntimeException("server died")))
    }
}
