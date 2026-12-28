package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class EventBatchParserTest {

    @Test
    fun parsesObjectFormWithHasMore() {
        val batch = parseEventBatch("""{"events":["a","b"],"hasMore":true}""")

        assertEquals(listOf("a", "b"), batch.events)
        assertTrue(batch.hasMore)
    }

    @Test
    fun parsesObjectFormExhaustedAndMissingHasMore() {
        val exhausted = parseEventBatch("""{"events":[],"hasMore":false}""")
        val missing = parseEventBatch("""{"events":["a"]}""")

        assertEquals(emptyList<String>(), exhausted.events)
        assertFalse(exhausted.hasMore)
        assertEquals(listOf("a"), missing.events)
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
        val batch = parseEventBatch("""["a","b"]""")

        assertEquals(emptyList<String>(), batch.events)
        assertFalse(batch.hasMore)
    }

    @Test
    fun malformedPayloadIsEmptyExhaustedBatch() {
        val batch = parseEventBatch("not json")

        assertEquals(emptyList<String>(), batch.events)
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
