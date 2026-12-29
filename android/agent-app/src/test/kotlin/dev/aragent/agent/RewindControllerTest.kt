package dev.aragent.agent

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RewindControllerTest {

    /** Fake [AgentRuntime] whose [drainEvents] replays scripted batches. */
    private class FakeRuntime(batches: List<List<String>>, private val neverEmpty: Boolean = false) : AgentRuntime {
        private val remaining = ArrayDeque(batches)
        var drainCalls = 0
            private set

        override val disconnected: StateFlow<Boolean> = MutableStateFlow(false)

        override suspend fun connect(): Result<Unit> = Result.success(Unit)
        override suspend fun request(raw: String): String = ""
        override suspend fun drainEvents(): EventBatch {
            drainCalls++
            // Scripted tokens become opaque JsonObjects (Wave 1 G4 wire
            // shape); only batch non-emptiness matters to the controller.
            fun token(name: String) = buildJsonObject { put("type", name) }
            if (neverEmpty) return EventBatch(listOf(token("stale")), hasMore = true)
            val batch = remaining.removeFirstOrNull() ?: emptyList()
            return EventBatch(batch.map(::token), hasMore = remaining.isNotEmpty())
        }
        override suspend fun setForeground(active: Boolean) = Unit
        override suspend fun close() = Unit
        override suspend fun routerStatus(): Result<String> = Result.success("")
        override suspend fun startRouter(): Result<String> = Result.success("")
        override suspend fun stopRouter(): Result<Int> = Result.success(0)
        override suspend fun managementSecret(): String = ""
        override suspend fun openCodeKeyPresent(): Boolean = false
        override suspend fun setOpenCodeKey(value: String) = Unit
    }

    @Test
    fun initialStateIsEmptyEpochZeroNoTarget() {
        val controller = RewindController()

        assertEquals(0L, controller.epoch)
        assertNull(controller.targetSessionId)
        assertFalse(controller.isSuppressed("s1"))
    }

    @Test
    fun beginSuppressedSessionBumpsEpochAndSetsTarget() {
        // RewindController.kt:31-35.
        val controller = RewindController()

        controller.begin("s1")

        assertTrue(controller.isSuppressed("s1"))
        assertEquals(1L, controller.epoch)
        assertEquals("s1", controller.targetSessionId)
    }

    @Test
    fun beginSecondSessionKeepsFirstSuppressedAndRetargetsToLatest() {
        val controller = RewindController()
        controller.begin("s1")
        controller.begin("s2")

        assertTrue(controller.isSuppressed("s1"))
        assertTrue(controller.isSuppressed("s2"))
        assertEquals(2L, controller.epoch)
        assertEquals("s2", controller.targetSessionId)
    }

    @Test
    fun endRemovesSuppressionButEpochAndTargetStay() {
        // RewindController.kt:37-39 removes only the suppression entry;
        // epoch/targetSessionId persist (class doc :15-18) so a stale
        // batch drained after unsuppression is still dropped.
        val controller = RewindController()
        controller.begin("s1")
        val epochAtBegin = controller.epoch

        controller.end("s1")

        assertFalse(controller.isSuppressed("s1"))
        assertEquals(epochAtBegin, controller.epoch)
        assertEquals("s1", controller.targetSessionId)
        assertTrue(controller.isStaleBatch(epochAtBegin - 1, "s1"))
    }

    @Test
    fun endUnknownSessionDoesNotTouchEpochOrTarget() {
        val controller = RewindController()
        controller.begin("s1")

        controller.end("other")

        assertTrue(controller.isSuppressed("s1"))
        assertEquals(1L, controller.epoch)
        assertEquals("s1", controller.targetSessionId)
    }

    @Test
    fun beginAfterEndResuppressesAndBumpsEpochAgain() {
        val controller = RewindController()
        controller.begin("s1")
        controller.end("s1")

        controller.begin("s1")

        assertTrue(controller.isSuppressed("s1"))
        assertEquals(2L, controller.epoch)
        assertEquals("s1", controller.targetSessionId)
    }

    @Test
    fun isSuppressedNullSessionIsAlwaysFalse() {
        // RewindController.kt:41-42 — null guard before set membership.
        val controller = RewindController()
        assertFalse(controller.isSuppressed(null))

        controller.begin("s1")
        assertFalse(controller.isSuppressed(null))
        assertFalse(controller.isSuppressed("s2"))
    }

    @Test
    fun isStaleBatchRequiresMismatchedEpochAndTargetSession() {
        // RewindController.kt:46-49: batchEpoch != epoch &&
        // eventSession != null && eventSession == targetSessionId.
        val controller = RewindController()
        controller.begin("s1") // epoch 1, target s1

        assertTrue(controller.isStaleBatch(0L, "s1")) // pre-rewind batch
        assertFalse(controller.isStaleBatch(1L, "s1")) // current epoch
        assertTrue(controller.isStaleBatch(2L, "s1")) // any mismatch
        assertFalse(controller.isStaleBatch(0L, "s2")) // other session
        assertFalse(controller.isStaleBatch(0L, null)) // null session
        assertFalse(controller.isStaleBatch(1L, null))
    }

    @Test
    fun isStaleBatchWithNoRewindIsAlwaysFalse() {
        val controller = RewindController() // epoch 0, target null

        assertFalse(controller.isStaleBatch(0L, "s1"))
        assertFalse(controller.isStaleBatch(0L, null))
        // Epoch mismatch alone is not enough: no target session set.
        assertFalse(controller.isStaleBatch(99L, "s1"))
    }

    @Test
    fun isStaleBatchFollowsLatestTargetAfterSecondBegin() {
        val controller = RewindController()
        controller.begin("s1") // epoch 1
        controller.begin("s2") // epoch 2, target s2
        controller.end("s2")

        assertFalse(controller.isStaleBatch(1L, "s1")) // no longer target
        assertTrue(controller.isStaleBatch(1L, "s2")) // target, stale epoch
        assertFalse(controller.isStaleBatch(2L, "s2")) // current epoch
    }

    @Test
    fun drainDiscardsUntilQueueIsEmpty() = runTest {
        // RewindController.kt:54-58.
        val controller = RewindController()
        val runtime = FakeRuntime(listOf(listOf("e1"), listOf("e2", "e3"), emptyList()))

        controller.drain(runtime)

        assertEquals(3, runtime.drainCalls)
    }

    @Test
    fun drainOnEmptyQueueCallsRuntimeOnce() = runTest {
        val controller = RewindController()
        val runtime = FakeRuntime(emptyList())

        controller.drain(runtime)

        assertEquals(1, runtime.drainCalls)
    }

    @Test
    fun drainIsBoundedWhenQueueNeverEmpties() = runTest {
        // Bounded loop: the call on which the counter reaches 100 still
        // runs drainEvents() before breaking, so a permanently non-empty
        // queue (events present, hasMore set) is polled exactly 101 times.
        val controller = RewindController()
        val runtime = FakeRuntime(emptyList(), neverEmpty = true)

        controller.drain(runtime)

        assertEquals(101, runtime.drainCalls)
    }
}
