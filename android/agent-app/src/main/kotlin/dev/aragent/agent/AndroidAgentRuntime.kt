@file:Suppress("TooGenericExceptionCaught")

package dev.aragent.agent

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.IBinder
import android.os.RemoteException
import dev.aragent.core.diagnostics.DiagLog
import dev.aragent.core.nativebridge.NativeLog
import dev.aragent.core.nativebridge.RouterClient
import dev.aragent.core.routerui.RouterConfigs
import java.io.File
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject
import kotlinx.serialization.json.JsonPrimitive

/** Agent app's router port, passed explicitly to [RouterConfigs] (no shared default). */
internal const val AGENT_ROUTER_PORT = 8299

/** Parses one `drainEvents` payload. The sole wire format is the
 *  envelope `{"events":[...],"hasMore":bool}` (missing `hasMore`
 *  defaults to false). Malformed or non-envelope input (including a
 *  bare JSON array) yields an empty, exhausted batch. */
internal fun parseEventBatch(raw: String): EventBatch {
    val root = runCatching { Json.parseToJsonElement(raw) }.getOrNull()
        ?: return EventBatch(emptyList(), hasMore = false)
    // Events embed as raw JSON objects in the envelope, so
    // this single parse yields the JsonObjects directly — downstream
    // never re-parses per-event text. Non-object elements (impossible
    // from our Rust encoder) are skipped, preserving batch order.
    fun objects(array: JsonArray): List<JsonObject> =
        array.mapNotNull { it as? JsonObject }
    return when (root) {
        is JsonObject -> EventBatch(
            events = (root["events"] as? JsonArray)?.let(::objects) ?: emptyList(),
            hasMore = (root["hasMore"] as? JsonPrimitive)?.booleanOrNull ?: false,
        ).also { batch ->
            batch.transportLost =
                (root["transportLost"] as? JsonPrimitive)?.booleanOrNull == true
        }
        else -> EventBatch(emptyList(), hasMore = false)
    }
}

/** True when [error] (or a cause) is a Binder `TransactionTooLarge`
 *  failure — a payload-size signal, never a dead-server signal. */
internal fun isTransactionTooLarge(error: Throwable): Boolean {
    var current: Throwable? = error
    while (current != null) {
        if (current.javaClass.name.contains("TransactionTooLarge") ||
            current.message?.contains("TransactionTooLarge") == true
        ) {
            return true
        }
        current = current.cause
    }
    return false
}

private fun isRouterFailurePayload(raw: String): Boolean {
    val root = runCatching {
        Json.parseToJsonElement(raw) as? JsonObject
    }.getOrNull() ?: return true
    return root["status"]?.jsonPrimitive?.contentOrNull == "error"
}

private fun logFailure(event: String, message: String, error: Throwable) {
    DiagLog.w(
        "runtime",
        event,
        message,
        mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
        error,
    )
}

private fun errorResponse(message: String): String = buildJsonObject {
    put("v", 1)
    put("id", "")
    put("ok", false)
    putJsonObject("error") {
        put("code", "Internal")
        put("message", message)
    }
}.toString()

/** Best-effort suspending stop: failures are logged, caller
 *  cancellation is not. */
private suspend fun stopClientQuietly(client: RouterClient?) {
    try {
        client?.stop()
    } catch (error: CancellationException) {
        throw error
    } catch (error: Throwable) {
        logFailure("stop_client_failed", "router client stop failed", error)
    }
}

/** Attachment staging file operations, extracted from
 *  [AndroidAgentRuntime] (move-only). */
private class AttachmentStagingSupport(private val stagingDir: File) {

    suspend fun stageAttachment(bytes: ByteArray): String? =
        withContext(Dispatchers.IO) {
            runCatching {
                stagingDir.mkdirs()
                val name = "att-${java.util.UUID.randomUUID()}.bin"
                File(stagingDir, name).writeBytes(bytes)
                name
            }.getOrNull()
        }

    @Suppress("MagicNumber")
    suspend fun stageAttachmentStream(
        input: java.io.InputStream,
        inlineThresholdBytes: Int,
        maxBytes: Int,
    ): StreamedAttachment? = withContext(Dispatchers.IO) {
        runCatching {
            val buffer = java.io.ByteArrayOutputStream()
            val chunk = ByteArray(16 * 1024)
            var total = 0L
            var spillFile: File? = null
            var spillOut: java.io.FileOutputStream? = null
            try {
                while (true) {
                    val read = input.read(chunk)
                    if (read < 0) break
                    total += read
                    if (total > maxBytes.toLong() + 1L) {
                        spillOut?.close()
                        spillFile?.delete()
                        return@runCatching null
                    }
                    if (spillOut == null && total <= inlineThresholdBytes) {
                        buffer.write(chunk, 0, read)
                    } else {
                        if (spillOut == null) {
                            stagingDir.mkdirs()
                            val name = "att-${java.util.UUID.randomUUID()}.bin"
                            val file = File(stagingDir, name)
                            spillFile = file
                            spillOut = file.outputStream()
                            spillOut.write(buffer.toByteArray())
                            buffer.reset()
                        }
                        spillOut.write(chunk, 0, read)
                    }
                }
                val file = spillFile
                val out = spillOut
                if (file != null && out != null) {
                    out.flush()
                    out.close()
                    StreamedAttachment.Staged(file.name, total)
                } else {
                    StreamedAttachment.Inline(buffer.toByteArray())
                }
            } catch (t: Throwable) {
                spillOut?.close()
                spillFile?.delete()
                throw t
            }
        }.fold(
            onSuccess = { it },
            onFailure = { error ->
                if (error is CancellationException) throw error
                null
            },
        )
    }

    fun deleteStagedAttachment(name: String) {
        if (name.isBlank() || name.contains('/') || name.contains("..")) return
        runCatching { File(stagingDir, name).delete() }
    }
}

/** Host config RPCs over [request], extracted from
 *  [AndroidAgentRuntime] (move-only). */
private class RuntimeConfigRpcSupport(
    private val request: suspend (String) -> String,
) {
    /** Receives every `config.patch` result (null on RPC failure);
     *  the VM consumes it for transient pending-config badges. */
    var onConfigReloadReport: ((JsonObject?) -> Unit)? = null

    /** Host config RPC helper: sends [method] with [params] and
     *  returns the `result` object on an `ok` envelope, else null
     *  (rejected/failed is logged, never thrown — config is a
     *  best-effort surface over the authoritative file store). */
    suspend fun configRpc(method: String, params: JsonObject): JsonObject? {
        val response =
            request(
                buildJsonObject {
                    put("v", 1)
                    put("id", method)
                    put("method", method)
                    put("params", params)
                }.toString(),
            )
        val envelope = runCatching { Json.parseToJsonElement(response).jsonObject }.getOrNull()
        val ok = envelope?.get("ok")?.jsonPrimitive?.booleanOrNull == true
        val result = envelope?.get("result")?.jsonObject
        if (!ok || result == null) {
            NativeLog.w("RPC $method failed: $response")
            return null
        }
        return result
    }

    suspend fun configEffective(): JsonObject? =
        configRpc("config.get", buildJsonObject {})

    suspend fun configPatch(toml: String): JsonObject? {
        val result = configRpc("config.patch", buildJsonObject { put("toml", toml) })
        onConfigReloadReport?.invoke(result)
        return result
    }

    suspend fun configSetRaw(text: String): JsonObject? =
        configRpc("config.set_raw", buildJsonObject { put("text", text) })

    /** Applies the project-hooks enabled flag for [sessionId] via the
     *  host `hooks.set_enabled` RPC; true only on an `ok` result
     *  envelope (same [configRpc] helper pattern as config RPCs). */
    suspend fun setHooksEnabled(sessionId: String, enabled: Boolean): Boolean {
        if (sessionId.isBlank()) return false
        return configRpc(
            "hooks.set_enabled",
            buildJsonObject {
                put("session_id", sessionId)
                put("enabled", enabled)
            },
        ) != null
    }

    suspend fun mcpList(): JsonObject? =
        configRpc("mcp.list", buildJsonObject {})

    suspend fun setMcpEnabled(server: String, enabled: Boolean): Boolean {
        if (server.isBlank()) return false
        return configRpc(
            "mcp.set_enabled",
            buildJsonObject {
                put("server", server)
                put("enabled", enabled)
            },
        ) != null
    }

    suspend fun trustMcp(server: String, expectedHash: String): Boolean {
        if (server.isBlank() || expectedHash.isBlank()) return false
        return configRpc(
            "mcp.trust",
            buildJsonObject {
                put("server", server)
                put("expected_hash", expectedHash)
            },
        ) != null
    }

    suspend fun refreshMcp(server: String?): Boolean {
        val params = buildJsonObject {
            if (server != null) put("server", server)
        }
        return configRpc("mcp.refresh", params) != null
    }

    /** Records user trust for the current project-hooks snapshot via
     *  the host `hooks.trust` RPC; true only on an `ok` envelope. */
    suspend fun trustProjectHooks(sessionId: String): Boolean {
        if (sessionId.isBlank()) return false
        return configRpc(
            "hooks.trust",
            buildJsonObject { put("session_id", sessionId) },
        ) != null
    }
}

/** Permission-mode / thinking-level prefs+config migration,
 *  extracted from [AndroidAgentRuntime] (move-only). */
private class RuntimePreferencesSupport(
    private val preferences: AgentPreferences,
    private val request: suspend (String) -> String,
    private val configRpcSupport: RuntimeConfigRpcSupport,
) {
    /** Whether the last [permissionMode] read produced a real
     *  stored/configured value (vs a display fallback). */
    @Volatile
    private var permissionModeKnown: Boolean = true

    suspend fun permissionMode(): String {
        // Legacy prefs win while present (pre-migration installs);
        // once migrated/cleared, config.toml is the source of
        // truth — reading prefs alone would fabricate "yolo" on
        // every cold start and clobber the configured mode.
        val stored = preferences.permissionModeStored()
            ?.takeIf { it in AgentPreferences.PERMISSION_MODES }
        val effective = if (stored == null) configRpcSupport.configEffective() else null
        val configured = effective?.get("config")?.jsonObject
            ?.get("permissions.mode")?.jsonPrimitive?.contentOrNull
            ?.takeIf { it in AgentPreferences.PERMISSION_MODES }
        // Only a stored or validly configured mode may be pushed
        // back by the cold-start restore; fallbacks are
        // display-only (RPC failure fail-closed to prompt; absent
        // or invalid key keeps the yolo default) and must never
        // be written over config.toml.
        permissionModeKnown = stored != null || configured != null
        return stored ?: configured ?: if (effective == null) "prompt" else "yolo"
    }

    suspend fun permissionModeConfigKnown(): Boolean = permissionModeKnown

    suspend fun setPermissionMode(mode: String): Boolean {
        // Fail closed: an unknown mode string never widens to the
        // permissive `yolo` default; it applies `prompt` instead.
        val applied = mode.takeIf { it in AgentPreferences.PERMISSION_MODES } ?: "prompt"
        val response = request(
            buildJsonObject {
                put("v", 1)
                put("id", "policy-set")
                put("method", "policy.set")
                putJsonObject("params") { put("mode", applied) }
            }.toString(),
        )
        val result = runCatching { Json.parseToJsonElement(response).jsonObject }.getOrNull()
        val acknowledged = result?.get("ok")?.jsonPrimitive?.content == "true"
        if (!acknowledged) {
            NativeLog.w("policy.set ($applied) not applied: $response")
            return false
        }
        // Persist to config.toml (source of truth); prefs are the
        // fallback only when the config write is rejected, so a
        // later cold start cannot resurrect a stale prefs value
        // over the configured one.
        if (configRpcSupport.configPatch("[permissions]\nmode = \"$applied\"\n") != null) {
            preferences.clearPermissionMode()
        } else {
            preferences.setPermissionMode(applied)
        }
        return true
    }

    suspend fun migrateLegacyPermissionMode() {
        migrateLegacyThinkingLevel()
        val stored = preferences.permissionModeStored() ?: return
        if (stored !in AgentPreferences.PERMISSION_MODES) return
        // Bridge parses before writing; a rejected patch (e.g.
        // unknown mode spelling) leaves the prefs key in place,
        // and the legacy value keeps applying via `policy.set`.
        val patched = configRpcSupport.configPatch("[permissions]\nmode = \"$stored\"\n")
        if (patched != null) {
            preferences.clearPermissionMode()
        }
    }

    /** One-time `custom_thinking_level` prefs → `execution.
     *  thinking_level` migration (same pattern as permission
     *  mode): a stored level is patched into config.toml and
     *  the prefs key cleared only on success; a rejected patch
     *  keeps the legacy value applying on the next send. */
    private suspend fun migrateLegacyThinkingLevel() {
        val level = preferences.customThinkingLevel()?.trim()?.takeIf { it.isNotEmpty() }
            ?: return
        // Never overwrite an explicit config value with the stale
        // legacy prefs level; drop the legacy key instead.
        val configured = configRpcSupport.configEffective()
            ?.get("config")?.jsonObject
            ?.get("execution.thinking_level")?.jsonPrimitive?.contentOrNull
            ?.trim()?.takeIf { it.isNotEmpty() }
        if (configured != null) {
            preferences.setCustomThinkingLevel(null)
            return
        }
        val escaped = tomlStringContent(level)
        val patched = configRpcSupport.configPatch("[execution]\nthinking_level = \"$escaped\"\n")
        if (patched != null) {
            preferences.setCustomThinkingLevel(null)
        }
    }

    suspend fun customThinkingLevel(): String? =
        // Prefs first (pre-migration), then the migrated config
        // value, so a cleared prefs key does not lose the level
        // on the next cold start.
        preferences.customThinkingLevel()
            ?: configRpcSupport.configEffective()
                ?.get("config")?.jsonObject
                ?.get("execution.thinking_level")?.jsonPrimitive?.contentOrNull
                ?.trim()?.takeIf { it.isNotEmpty() }

    suspend fun setCustomThinkingLevel(level: String?) {
        val cleaned = level?.trim()?.takeIf { it.isNotEmpty() }
        // Legacy prefs stay as the fallback only until the config
        // patch lands: config.toml is the single source of truth
        // for both set and clear, so the read-back above can never
        // resurrect a stale prefs level over the configured one.
        // On a successful patch the prefs key is cleared, which
        // also keeps migrateLegacyThinkingLevel a no-op for this
        // value instead of racing it. A rejected patch leaves the
        // prefs value applying via the legacy flow / migration.
        preferences.setCustomThinkingLevel(cleaned)
        val escaped = tomlStringContent(cleaned.orEmpty())
        if (configRpcSupport.configPatch("[execution]\nthinking_level = \"$escaped\"\n") != null) {
            preferences.setCustomThinkingLevel(null)
        }
    }

    suspend fun setHooksEnabled(enabled: Boolean): Boolean {
        // Host `hooks.set_enabled` requires the target session id
        // (engine `HooksSetEnabledParams`); the last opened session
        // is the one the UI is showing. No known session → nothing
        // live to toggle.
        val sessionId =
            preferences.lastOpenedSessionId()?.trim()?.takeIf { it.isNotEmpty() } ?: return false
        val params = buildJsonObject {
            put("session_id", sessionId)
            put("enabled", enabled)
        }
        return configRpcSupport.configRpc("hooks.set_enabled", params) != null
    }

    /** TOML basic-string content escaping for hand-built patches. */
    private fun tomlStringContent(value: String): String =
        value.replace("\\", "\\\\").replace("\"", "\\\"")
}

/**
 * Android host: starts `:router`, binds `:server` through AIDL, and forwards
 * the JSON protocol. It never links `libaragent_android.so` in the UI process.
 */
internal class AndroidAgentRuntime(
    context: Context,
    private val preferences: AgentPreferences,
) : AgentRuntime {
    private val appContext = context.applicationContext
    private val stateMutex = Mutex()
    private var routerClient: RouterClient? = null
    private var routerLifecycle = 0L

    private val configRpcSupport = RuntimeConfigRpcSupport { raw -> request(raw) }

    private val preferencesSupport = RuntimePreferencesSupport(
        preferences = preferences,
        request = { raw -> request(raw) },
        configRpcSupport = configRpcSupport,
    )

    // Router start runs fire-and-forget on this scope: startup must not
    // block on router availability verification (the native start waits
    // for readiness internally). Guarded by stateMutex.
    // Recreated per connect after close() cancels it (see close()).
    private var routerStartScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var routerStartJob: Job? = null
    // Emitted when the fire-and-forget router start settles (success or
    // failure) so the VM can refresh status/models without a startup gate.
    private val _routerStartSettled = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    override val routerStartSettled: Flow<Unit> = _routerStartSettled.asSharedFlow()

    private fun credentials(): RouterCredentials =
        RouterCredentials.from(preferences.routerKeysStore)

    // Guarded by stateMutex: close() is idempotent, connect() reopens.
    @Volatile
    private var closed = false
    private var connection: ServiceConnection? = null
    private var serviceStarted = false

    @Volatile
    private var service: IAgentService? = null

    @Volatile
    private var desiredForeground = false

    @Volatile
    private var lastManagementSecret: String? = null

    private val _disconnected = MutableStateFlow(false)
    override val disconnected: StateFlow<Boolean> = _disconnected.asStateFlow()

    /** Private attachment staging dir (sibling of sessions/workspaces
     *  under filesDir/agent): the native bridge derives the same path
     *  from the sessions dir parent and sweeps it at startup. */
    private val stagingDir: File = File(appContext.filesDir, "agent/staging")

    /** App-private default workspace root shared with the native bridge. */
    private val defaultWorkspaceDir: File =
        File(appContext.filesDir, "agent/workspace/default").apply { mkdirs() }

    private val stagingSupport = AttachmentStagingSupport(stagingDir)

    override suspend fun stageAttachment(bytes: ByteArray): String? =
        stagingSupport.stageAttachment(bytes)

    override fun stagingDir(): File = stagingDir

    override fun workspaceDir(): File = defaultWorkspaceDir

    override suspend fun stageAttachmentStream(
        input: java.io.InputStream,
        inlineThresholdBytes: Int,
        maxBytes: Int,
    ): StreamedAttachment? =
        stagingSupport.stageAttachmentStream(input, inlineThresholdBytes, maxBytes)

    override fun deleteStagedAttachment(name: String) =
        stagingSupport.deleteStagedAttachment(name)

    override suspend fun connect(): Result<Unit> = withContext(Dispatchers.IO) {
        stateMutex.withLock {
            if (service != null) return@withLock Result.success(Unit)
            cleanupLocked()
            var client: RouterClient? = null
            var conn: ServiceConnection? = null
            var proxy: IAgentService? = null
            var started = false
            var bound = false
            try {
                val credentials = credentials()
                val apiKey = credentials.apiKey()
                val managementSecret = credentials.managementSecret()
                lastManagementSecret = managementSecret
                val openCodeKeyValue = credentials.openCodeKey()

                val newClient = RouterClient(appContext)
                client = newClient
                newClient.bind()
                val stateDir = File(appContext.filesDir, "router").apply { mkdirs() }
                val baseUrl = RouterConfigs.defaultBaseUrl(AGENT_ROUTER_PORT)
                // Fire-and-forget: do not block startup on the router
                // becoming available/ready. The native start still runs
                // (and internally waits for readiness), but connect()
                // proceeds to bind/init the engine with the loopback
                // base URL right away; router status polling and the
                // provider sheet surface later failures.
                if (routerStartScope.coroutineContext[Job]?.isCancelled == true) {
                    routerStartScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
                }
                routerStartJob = routerStartScope.launch {
                    val raw = runCatching {
                        newClient.start(
                            RouterConfigs.build(stateDir, apiKey, managementSecret, port = AGENT_ROUTER_PORT, openCodeKey = openCodeKeyValue),
                        )
                    }.getOrElse { failure ->
                        if (failure is CancellationException) throw failure
                        NativeLog.w("router start failed: ${failure.message}")
                        null
                    }
                    if (raw != null && RouterConfigs.baseUrl(raw) == null) {
                        val status = runCatching {
                            Json.parseToJsonElement(raw).jsonObject["status"]?.jsonPrimitive?.contentOrNull
                        }.getOrNull()
                        NativeLog.w("router start returned error status: ${status ?: "unknown"}")
                    }
                    _routerStartSettled.tryEmit(Unit)
                }
                currentCoroutineContext().ensureActive()

                val sessionsDir = File(appContext.filesDir, "agent/sessions").apply { mkdirs() }
                val workspaceDir = defaultWorkspaceDir

                val deferred = CompletableDeferred<IAgentService>()
                val serviceConnection = object : ServiceConnection {
                    override fun onServiceConnected(name: ComponentName?, binder: IBinder?) {
                        val connectedProxy = IAgentService.Stub.asInterface(binder)
                        if (connectedProxy != null) {
                            deferred.complete(connectedProxy)
                        } else {
                            deferred.completeExceptionally(IllegalStateException("server binder is null"))
                        }
                    }

                    override fun onServiceDisconnected(name: ComponentName?) {
                        if (connection === this) {
                            service = null
                            VerboseLogBridge.onSetVerboseUntil = null
                            _disconnected.value = true
                            runCatching { appContext.unbindService(this) }
                                .onFailure {
                                    logFailure(
                                        "unbind_on_service_disconnected_failed",
                                        "unbind after server disconnect failed",
                                        it,
                                    )
                                }
                            connection = null
                        }
                        deferred.completeExceptionally(IllegalStateException("server process disconnected"))
                    }

                    override fun onBindingDied(name: ComponentName?) {
                        if (connection === this) {
                            service = null
                            VerboseLogBridge.onSetVerboseUntil = null
                            _disconnected.value = true
                            runCatching { appContext.unbindService(this) }
                                .onFailure {
                                    logFailure(
                                        "unbind_on_binding_died_failed",
                                        "unbind after server binding died failed",
                                        it,
                                    )
                                }
                            connection = null
                        }
                        deferred.completeExceptionally(IllegalStateException("server binding died"))
                    }
                }
                conn = serviceConnection
                val intent = Intent(appContext, AgentService::class.java)
                appContext.startForegroundService(intent)
                started = true
                if (!appContext.bindService(intent, serviceConnection, Context.BIND_AUTO_CREATE)) {
                    error("could not bind server process")
                }
                bound = true
                currentCoroutineContext().ensureActive()
                val boundProxy = try {
                    withTimeout(CONNECT_TIMEOUT_MS) { deferred.await() }
                } catch (timeout: TimeoutCancellationException) {
                    error("timed out waiting for server process")
                }
                proxy = boundProxy
                currentCoroutineContext().ensureActive()
                val initResult = boundProxy.initRuntime(
                    sessionsDir.absolutePath,
                    workspaceDir.absolutePath,
                    baseUrl,
                    apiKey,
                )
                currentCoroutineContext().ensureActive()
                val initJson = runCatching { Json.parseToJsonElement(initResult).jsonObject }
                    .getOrElse { error("invalid runtime init response") }
                if (initJson["ok"]?.jsonPrimitive?.booleanOrNull != true) {
                    val message = initJson["error"]?.jsonPrimitive?.contentOrNull ?: "runtime init failed"
                    error(message)
                }
                boundProxy.setForeground(desiredForeground)
                service = boundProxy
                // Live verbose toggle bridge + immediate sync of the
                // current window to the freshly bound :server process.
                VerboseLogBridge.onSetVerboseUntil = { until ->
                    runCatching { boundProxy.setVerboseUntil(until) }
                        .onFailure { logFailure("set_verbose_failed", "setVerboseUntil RPC failed", it) }
                }
                runCatching { boundProxy.setVerboseUntil(DiagLog.verboseUntil()) }
                    .onFailure { logFailure("set_verbose_failed", "initial verbose sync failed", it) }
                routerClient = newClient
                connection = serviceConnection
                serviceStarted = true
                closed = false
                _disconnected.value = false
                Result.success(Unit)
            } catch (error: Throwable) {
                routerStartJob?.cancel()
                routerStartJob = null
                runCatching { proxy?.shutdown() }
                    .onFailure {
                        logFailure("teardown_proxy_shutdown_failed", "proxy shutdown during teardown failed", it)
                    }
                if (bound) {
                    conn?.let {
                        runCatching { appContext.unbindService(it) }
                            .onFailure { failure ->
                                logFailure(
                                    "teardown_unbind_failed",
                                    "unbind during teardown failed",
                                    failure,
                                )
                            }
                    }
                }
                try {
                    stopClientQuietly(client)
                } catch (failure: RuntimeException) {
                    // Teardown continues below; a CancellationException
                    // from the original failure is rethrown at the end.
                    if (failure !is CancellationException) {
                        logFailure(
                            "teardown_stop_client_failed",
                            "router client stop during teardown failed",
                            failure,
                        )
                    }
                }
                runCatching { client?.unbind() }
                    .onFailure {
                        logFailure("teardown_client_unbind_failed", "router client unbind during teardown failed", it)
                    }
                if (started) {
                    runCatching { appContext.stopService(Intent(appContext, AgentService::class.java)) }
                        .onFailure {
                            logFailure(
                                "teardown_stop_service_failed",
                                "stop server service during teardown failed",
                                it,
                            )
                        }
                }
                if (error is CancellationException) throw error
                Result.failure(error)
            }
        }
    }

    override suspend fun request(raw: String): String = withContext(Dispatchers.IO) {
        val proxy = service ?: return@withContext errorResponse("runtime is not connected")
        try {
            proxy.request(raw)
        } catch (error: RemoteException) {
            // An oversized reply (e.g. models list)
            // hits TransactionTooLarge — the connection is healthy, so
            // keep it (same semantics as drainEvents) instead of
            // tearing the session down as "connection lost".
            if (isTransactionTooLarge(error)) {
                NativeLog.w("request: transaction too large, keeping connection")
                return@withContext errorResponse("response too large")
            }
            logFailure("request_connection_lost", "request failed: server connection lost", error)
            handleConnectionLost(proxy)
            errorResponse("server connection lost")
        } catch (error: Throwable) {
            if (isTransactionTooLarge(error)) {
                NativeLog.w("request: transaction too large, keeping connection")
                return@withContext errorResponse("response too large")
            }
            logFailure("request_failed", "runtime request failed", error)
            errorResponse("runtime request failed")
        }
    }

    override suspend fun drainEvents(): EventBatch = withContext(Dispatchers.IO) {
        fun lost() = EventBatch(emptyList(), hasMore = false).also { it.transportLost = true }
        val proxy = service ?: return@withContext EventBatch(emptyList(), hasMore = false)
        val raw = try {
            proxy.drainEvents()
        } catch (error: RemoteException) {
            if (isTransactionTooLarge(error)) {
                NativeLog.w("drainEvents: transaction too large, keeping connection")
                return@withContext lost()
            }
            logFailure("drain_connection_lost", "drainEvents failed: server connection lost", error)
            handleConnectionLost(proxy)
            return@withContext EventBatch(emptyList(), hasMore = false)
        } catch (error: Throwable) {
            if (isTransactionTooLarge(error)) {
                NativeLog.w("drainEvents: transaction too large, keeping connection")
            } else {
                logFailure("drain_failed", "drainEvents failed", error)
            }
            return@withContext lost()
        }
        parseEventBatch(raw).also { batch ->
            // F2: malformed/non-envelope payload after a Rust pop is loss.
            val malformedEnvelope = batch.events.isEmpty() &&
                !batch.hasMore &&
                raw.isNotBlank() &&
                !raw.contains("\"events\"")
            if (malformedEnvelope) {
                batch.transportLost = true
            }
        }
    }

    override suspend fun setForeground(active: Boolean) {
        desiredForeground = active
        withContext(Dispatchers.IO) {
            stateMutex.withLock {
                val proxy = service ?: return@withLock
                val desired = desiredForeground
                try {
                    proxy.setForeground(desired)
                } catch (error: RemoteException) {
                    logFailure("set_foreground_connection_lost", "setForeground connection lost", error)
                    handleConnectionLost(proxy)
                } catch (error: Throwable) {
                    logFailure("set_foreground_failed", "setForeground failed", error)
                }
            }
        }
    }

    override suspend fun close() {
        withContext(Dispatchers.IO) {
            stateMutex.withLock {
                if (closed) return@withLock
                closed = true
                cleanupLocked()
                routerStartScope.cancel()
                _disconnected.value = false
            }
        }
    }

    override suspend fun routerStatus(): Result<String> = withContext(Dispatchers.IO) {
        val lease = snapshotRouterLease()
            ?: return@withContext routerUnavailable()
        try {
            if (!isRouterLeaseCurrent(lease)) return@withContext routerUnavailable()
            val raw = lease.client.status()
            if (!isRouterLeaseCurrent(lease)) return@withContext routerUnavailable()
            if (isRouterFailurePayload(raw)) {
                routerUnavailable()
            } else {
                Result.success(raw)
            }
        } catch (error: Throwable) {
            if (error is CancellationException) throw error
            logFailure("router_status_failed", "routerStatus failed", error)
            routerUnavailable()
        }
    }

    override suspend fun startRouter(): Result<String> = withContext(Dispatchers.IO) {
        val lease = snapshotRouterLease()
            ?: return@withContext routerUnavailable()
        try {
            if (!isRouterLeaseCurrent(lease)) return@withContext routerUnavailable()
            val credentials = credentials()
            val managementSecret = credentials.managementSecret()
            val stateDir = File(appContext.filesDir, "router").apply { mkdirs() }
            val config = RouterConfigs.build(
                stateDir,
                credentials.apiKey(),
                managementSecret,
                port = AGENT_ROUTER_PORT,
                openCodeKey = credentials.openCodeKey(),
            )
            if (!isRouterLeaseCurrent(lease)) return@withContext routerUnavailable()
            lastManagementSecret = managementSecret
            val raw = lease.client.start(config)
            if (!isRouterLeaseCurrent(lease)) return@withContext routerUnavailable()
            if (isRouterFailurePayload(raw)) {
                routerUnavailable()
            } else {
                Result.success(raw)
            }
        } catch (error: Throwable) {
            if (error is CancellationException) throw error
            logFailure("router_start_failed", "startRouter failed", error)
            routerUnavailable()
        }
    }

    override suspend fun stopRouter(): Result<Int> = withContext(Dispatchers.IO) {
        val lease = snapshotRouterLease()
            ?: return@withContext routerUnavailable()
        try {
            if (!isRouterLeaseCurrent(lease)) return@withContext routerUnavailable()
            val resultCode = lease.client.stop()
            if (!isRouterLeaseCurrent(lease)) return@withContext routerUnavailable()
            Result.success(resultCode)
        } catch (error: Throwable) {
            if (error is CancellationException) throw error
            logFailure("router_stop_failed", "stopRouter failed", error)
            routerUnavailable()
        }
    }

    private suspend fun snapshotRouterLease(): RouterClientLease? = stateMutex.withLock {
        routerClient?.let { RouterClientLease(it, routerLifecycle) }
    }

    private suspend fun isRouterLeaseCurrent(lease: RouterClientLease): Boolean =
        stateMutex.withLock {
            routerClient === lease.client && routerLifecycle == lease.generation
        }

    private fun routerUnavailable(): Result<Nothing> =
        Result.failure(IllegalStateException("router unavailable"))

    private data class RouterClientLease(
        val client: RouterClient,
        val generation: Long,
    )

    override suspend fun managementSecret(): String {
        lastManagementSecret?.let { return it }
        return withContext(Dispatchers.IO) {
            credentials().managementSecret().also { lastManagementSecret = it }
        }
    }

    override suspend fun openCodeKeyPresent(): Boolean = withContext(Dispatchers.IO) {
        credentials().openCodeKey().isNotBlank()
    }

    override suspend fun setOpenCodeKey(value: String) {
        withContext(Dispatchers.IO) { credentials().setOpenCodeKey(value) }
    }

    override suspend fun lastOpenedSessionId(): String? = preferences.lastOpenedSessionId()

    override suspend fun permissionMode(): String = preferencesSupport.permissionMode()

    override suspend fun permissionModeConfigKnown(): Boolean =
        preferencesSupport.permissionModeConfigKnown()

    override suspend fun setPermissionMode(mode: String): Boolean =
        preferencesSupport.setPermissionMode(mode)

    override suspend fun configEffective(): JsonObject? = configRpcSupport.configEffective()

    /** Receives every `config.patch` result (null on RPC failure);
     *  the VM consumes it for transient pending-config badges. */
    var onConfigReloadReport: ((JsonObject?) -> Unit)?
        get() = configRpcSupport.onConfigReloadReport
        set(value) {
            configRpcSupport.onConfigReloadReport = value
        }

    override suspend fun configPatch(toml: String): JsonObject? =
        configRpcSupport.configPatch(toml)

    override suspend fun configSetRaw(text: String): JsonObject? =
        configRpcSupport.configSetRaw(text)

    override suspend fun mcpList(): JsonObject? =
        configRpcSupport.mcpList()

    override suspend fun setMcpEnabled(server: String, enabled: Boolean): Boolean =
        configRpcSupport.setMcpEnabled(server, enabled)

    override suspend fun trustMcp(server: String, expectedHash: String): Boolean =
        configRpcSupport.trustMcp(server, expectedHash)

    override suspend fun refreshMcp(server: String?): Boolean =
        configRpcSupport.refreshMcp(server)

    suspend fun setHooksEnabled(sessionId: String, enabled: Boolean): Boolean =
        configRpcSupport.setHooksEnabled(sessionId, enabled)

    suspend fun trustProjectHooks(sessionId: String): Boolean =
        configRpcSupport.trustProjectHooks(sessionId)

    override suspend fun migrateLegacyPermissionMode() =
        preferencesSupport.migrateLegacyPermissionMode()

    override suspend fun customThinkingLevel(): String? =
        preferencesSupport.customThinkingLevel()

    override suspend fun setCustomThinkingLevel(level: String?) =
        preferencesSupport.setCustomThinkingLevel(level)

    override suspend fun setHooksEnabled(enabled: Boolean): Boolean =
        preferencesSupport.setHooksEnabled(enabled)

    override suspend fun setLastOpenedSessionId(id: String?) {
        preferences.setLastOpenedSessionId(id)
    }

    private fun handleConnectionLost(proxy: IAgentService) {
        if (service !== proxy) return
        service = null
        VerboseLogBridge.onSetVerboseUntil = null
        _disconnected.value = true
        DiagLog.i("runtime", "server_connection_lost", "server connection lost")
        connection?.let { conn ->
            runCatching { appContext.unbindService(conn) }
                .onFailure { logFailure("unbind_on_connection_lost_failed", "unbind after connection loss failed", it) }
        }
        connection = null
    }

    private suspend fun cleanupLocked() = withContext(NonCancellable) {
        routerLifecycle++
        routerStartJob?.cancel()
        routerStartJob = null
        val proxy = service
        service = null
        VerboseLogBridge.onSetVerboseUntil = null
        runCatching { proxy?.shutdown() }
            .onFailure { logFailure("cleanup_proxy_shutdown_failed", "proxy shutdown during cleanup failed", it) }
        connection?.let { conn ->
            runCatching { appContext.unbindService(conn) }
                .onFailure { logFailure("cleanup_unbind_failed", "unbind during cleanup failed", it) }
        }
        connection = null
        routerClient?.let { client ->
            stopClientQuietly(client)
            runCatching { client.unbind() }
                .onFailure {
                    logFailure(
                        "cleanup_client_unbind_failed",
                        "router client unbind during cleanup failed",
                        it,
                    )
                }
        }
        routerClient = null
        if (serviceStarted) {
            serviceStarted = false
            runCatching { appContext.stopService(Intent(appContext, AgentService::class.java)) }
                .onFailure {
                    logFailure(
                        "cleanup_stop_service_failed",
                        "stop server service during cleanup failed",
                        it,
                    )
                }
        }
    }

    private companion object {
        const val CONNECT_TIMEOUT_MS = 10_000L
    }
}
