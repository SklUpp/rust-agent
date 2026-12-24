package dev.aragent.agent

/**
 * Rewind suppression state (extracted from [AgentChatViewModel],
 * move-only).
 *
 * Sessions mid-rewind: live events are dropped in applyEvent until
 * the reload lands and the bridge queue is drained (rewind reuses
 * seqs, so stale cancelled-turn events would pass the watermark).
 *
 * [epoch] is bumped when a session enters rewind suppression. A
 * poll batch captures the epoch at drainEvents; a batch still in
 * flight when suppression begins (parsed during suspension) carries
 * the old epoch, so applyEvents drops its durable events for the
 * session. [targetSessionId] is the session targeted by the latest
 * rewind (set with the epoch bump, kept after suppression ends):
 * applyEvents must still drop a stale-epoch batch's events for this
 * session even though it is no longer suppressed.
 */
internal class RewindController {
    private val suppressedSessionIds = mutableSetOf<String>()

    @Volatile
    var epoch: Long = 0L
        private set

    @Volatile
    var targetSessionId: String? = null
        private set

    fun begin(sessionId: String) {
        suppressedSessionIds.add(sessionId)
        epoch++
        targetSessionId = sessionId
    }

    fun end(sessionId: String) {
        suppressedSessionIds.remove(sessionId)
    }

    fun isSuppressed(sessionId: String?): Boolean =
        sessionId != null && sessionId in suppressedSessionIds

    /** True when [eventSession] belongs to a batch drained before the
     *  latest rewind began (see class doc). */
    fun isStaleBatch(batchEpoch: Long, eventSession: String?): Boolean =
        batchEpoch != epoch &&
            eventSession != null &&
            eventSession == targetSessionId

    /** Discard buffered bridge events until the queue is empty
     *  (bounded), so no stale cancelled-turn event survives past
     *  unsuppression. */
    suspend fun drain(runtime: AgentRuntime) {
        var drains = 0
        while (true) {
            val batch = runtime.drainEvents()
            if (batch.events.isEmpty() && !batch.hasMore) break
            if (drains++ >= 100) break
        }
    }
}
