package dev.aragent.agent

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.serialization.json.JsonObject

/** One capped drain batch: [events] in emission order, [hasMore] when the
 *  server queue still holds more (drain again immediately, no sleep).
 *  Events are parsed JsonObjects (single parse of the whole envelope
 *  on the runtime side) — no per-event text parse downstream. */
data class EventBatch(val events: List<JsonObject>, val hasMore: Boolean) {
    /** Popped batch lost in transport (TooLarge/malformed/
     *  JNI or AIDL failure) — caller must resync, never treat as exhausted. */
    var transportLost: Boolean = false
}

/** Result of [AgentRuntime.stageAttachmentStream]: inline bytes stay
 *  RAM-bounded by the caller's threshold; staged names reference the
 *  private staging dir (containment-checked by the host bridge). */
sealed interface StreamedAttachment {
    data class Inline(val bytes: ByteArray) : StreamedAttachment
    data class Staged(val name: String, val size: Long) : StreamedAttachment
}

/** Narrow seam between Compose/ViewModel and the `:server`/`:router` hosts. */
interface AgentRuntime {
    val disconnected: StateFlow<Boolean>
    suspend fun connect(): Result<Unit>
    suspend fun request(raw: String): String
    suspend fun drainEvents(): EventBatch
    suspend fun setForeground(active: Boolean)
    suspend fun close()

    /** Fired once when a fire-and-forget router start settles. */
    val routerStartSettled: Flow<Unit> get() = emptyFlow()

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
    suspend fun managementSecret(): String = ""

    /** Whether the user-entered OpenCode Go plugin key is set (value never exposed). */
    suspend fun openCodeKeyPresent(): Boolean = false

    /**
     * Writes [bytes] into the private attachment staging dir and
     * returns the staged file name (relative, containment-checked by
     * the host bridge at prompt time), or null when staging is
     * unavailable. Staged attachments are materialized host-side into
     * the prompt; the file is deleted after acceptance.
     */
    suspend fun stageAttachment(bytes: ByteArray): String? = null

    /**
     * Streams [input] into the private staging dir without ever holding
     * the whole payload in memory: bytes up to [inlineThresholdBytes]
     * accumulate in RAM and return as [StreamedAttachment.Inline];
     * past the threshold the buffered prefix spills to a staged file
     * and the rest streams straight to disk, returning
     * [StreamedAttachment.Staged]. Aborts (deleting any temp file) as
     * soon as the stream exceeds [maxBytes] + 1 byte and returns null.
     */
    suspend fun stageAttachmentStream(
        input: java.io.InputStream,
        inlineThresholdBytes: Int,
        maxBytes: Int,
    ): StreamedAttachment? = null

    /** Private staging directory for [stageAttachmentStream] spills. */
    fun stagingDir(): java.io.File? = null

    /** App-private default workspace root (contains user project files). */
    fun workspaceDir(): java.io.File? = null

    /** Best-effort delete of a previously staged attachment by name. */
    fun deleteStagedAttachment(name: String) {}

    /** Persists (or clears, when blank) the OpenCode Go plugin key. */
    suspend fun setOpenCodeKey(value: String) = Unit

    /** Last opened session id persisted for cold-start reopen; null when unset. */
    suspend fun lastOpenedSessionId(): String? = null

    /** Persists [id] as the last opened session (clears when blank or null). */
    suspend fun setLastOpenedSessionId(id: String?) = Unit

    /** Persisted permission mode wire name (`yolo`/`accept`/
     *  `prompt`/`readonly`); `"yolo"` when unset. */
    suspend fun permissionMode(): String = "yolo"

    /** True when the last [permissionMode] result came from stored
     *  prefs or a valid config value (safe to push back on cold
     *  start); display fallbacks must never be persisted. */
    suspend fun permissionModeConfigKnown(): Boolean = true

    /**
     * Applies [mode] to the live engine policy and persists it
     * only after the engine acknowledges `policy.set`; false when
     * the push was not acknowledged (disconnected/failed).
     */
    suspend fun setPermissionMode(mode: String): Boolean = true

    /** Host `config.get` result (`config`/`provenance`/`warnings`/
     *  `meta`), or null when unavailable/failed. */
    suspend fun configEffective(): JsonObject? = null

    /** Host `config.patch` with a sparse TOML document; the
     *  result (reload `report`/`warnings`/`config`) or null on
     *  rejection/failure. */
    suspend fun configPatch(toml: String): JsonObject? = null

    /** Host `config.set_raw` with full editor text (parsed
     *  before any file write); the result or null on failure. */
    suspend fun configSetRaw(text: String): JsonObject? = null

    /** Host `mcp.list` result (servers/tools/trust state), or null
     *  when unavailable/failed. */
    suspend fun mcpList(): JsonObject? = null

    /** Host `mcp.set_enabled` (`server` + `enabled` params); true
     *  only on an acknowledged result envelope. */
    suspend fun setMcpEnabled(server: String, enabled: Boolean): Boolean = false

    /** Host `mcp.trust` (`server` + `expected_hash` params); true
     *  only on an acknowledged result envelope. The hash must be
     *  the one shown to the user — never trust without it. */
    suspend fun trustMcp(server: String, expectedHash: String): Boolean = false

    /** Host `mcp.refresh` (`server` param omitted when null);
     *  true only on an acknowledged result envelope. */
    suspend fun refreshMcp(server: String?): Boolean = false

    /**
     * One-time migration: a legacy DataStore `permission_mode`
     * (stored before `config.toml` existed) is written via
     * `config.patch` and the prefs key cleared on success.
     * No-op when nothing is stored or the patch is rejected
     * (the legacy value keeps applying via `policy.set`).
     */
    suspend fun migrateLegacyPermissionMode() = Unit

    /** Persisted custom (free-form) thinking level, or null. */
    suspend fun customThinkingLevel(): String? = null

    /** Persists the custom thinking level (clears when blank/null). */
    suspend fun setCustomThinkingLevel(level: String?) = Unit

    /**
     * Live-toggles project hooks for [sessionId] via the host
     * `hooks.set_enabled` RPC; false when blank or the host does not
     * acknowledge the toggle with an `ok` result envelope.
     */
    suspend fun setHooksEnabled(sessionId: String, enabled: Boolean): Boolean = false

    /**
     * Records user trust for the project-hooks snapshot of [sessionId]
     * via the host `hooks.trust` RPC; false when blank or the host does
     * not acknowledge it with an `ok` result envelope.
     */
    suspend fun trustProjectHooks(sessionId: String): Boolean = false

    /** Registers the callback receiving every config.patch result
     *  (null on RPC failure); hosts that do not reload config ignore it. */
    fun setConfigReloadListener(listener: ((JsonObject?) -> Unit)?) = Unit
}
