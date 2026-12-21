package dev.aragent.mini

import kotlinx.coroutines.flow.StateFlow

/** Narrow seam between Compose/ViewModel and the `:server`/`:router` hosts. */
interface MiniAgentRuntime {
    val disconnected: StateFlow<Boolean>
    suspend fun connect(): Result<Unit>
    suspend fun request(raw: String): String
    suspend fun drainEvents(): List<String>
    suspend fun setForeground(active: Boolean)
    suspend fun close()
}
