package dev.aragent.agent

import kotlinx.coroutines.flow.StateFlow

/** One capped drain batch: [events] in emission order, [hasMore] when the
 *  server queue still holds more (drain again immediately, no sleep). */
data class EventBatch(val events: List<String>, val hasMore: Boolean)

/** Narrow seam between Compose/ViewModel and the `:server`/`:router` hosts. */
interface AgentRuntime {
    val disconnected: StateFlow<Boolean>
    suspend fun connect(): Result<Unit>
    suspend fun request(raw: String): String
    suspend fun drainEvents(): EventBatch
    suspend fun setForeground(active: Boolean)
    suspend fun close()

    /**
     * Loopback router management only: never proxies remote URLs and never
     * returns or logs the local management secret.
     */
    suspend fun routerStatus(): Result<String>

    /** Starts the local router with the persisted loopback config; management only. */
    suspend fun startRouter(): Result<String>

    /** Stops the local router process without closing the agent connection. */
    suspend fun stopRouter(): Result<Int>

    /**
     * Returns the local loopback management secret for the in-app router panel
     * only. Callers must never persist it in UI state, logs, or chat payloads.
     */
    fun managementSecret(): String

    /** Whether the user-entered OpenCode Go plugin key is set (value never exposed). */
    fun openCodeKeyPresent(): Boolean

    /** Persists (or clears, when blank) the OpenCode Go plugin key. */
    fun setOpenCodeKey(value: String)

    /** Last opened session id persisted for cold-start reopen; null when unset. */
    fun lastOpenedSessionId(): String? = null

    /** Persists [id] as the last opened session (clears when blank or null). */
    fun setLastOpenedSessionId(id: String?) = Unit
}
