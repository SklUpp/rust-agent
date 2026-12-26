package dev.aragent.agent

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.IBinder
import android.os.RemoteException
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
    fun strings(array: JsonArray): List<String> =
        array.mapNotNull { (it as? JsonPrimitive)?.contentOrNull }
    return when (root) {
        is JsonObject -> EventBatch(
            events = (root["events"] as? JsonArray)?.let(::strings) ?: emptyList(),
            hasMore = (root["hasMore"] as? JsonPrimitive)?.booleanOrNull ?: false,
        )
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
                val workspaceDir = File(appContext.filesDir, "agent/workspace/default").apply { mkdirs() }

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
                            _disconnected.value = true
                            runCatching { appContext.unbindService(this) }
                            connection = null
                        }
                        deferred.completeExceptionally(IllegalStateException("server process disconnected"))
                    }

                    override fun onBindingDied(name: ComponentName?) {
                        if (connection === this) {
                            service = null
                            _disconnected.value = true
                            runCatching { appContext.unbindService(this) }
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
                if (bound) conn?.let { runCatching { appContext.unbindService(it) } }
                try {
                    stopClientQuietly(client)
                } catch (_: Throwable) {
                    // Teardown continues below; a CancellationException
                    // from the original failure is rethrown at the end.
                }
                runCatching { client?.unbind() }
                if (started) {
                    runCatching { appContext.stopService(Intent(appContext, AgentService::class.java)) }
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
            handleConnectionLost(proxy)
            errorResponse("server connection lost")
        } catch (error: Throwable) {
            errorResponse("runtime request failed")
        }
    }

    override suspend fun drainEvents(): EventBatch = withContext(Dispatchers.IO) {
        val proxy = service ?: return@withContext EventBatch(emptyList(), hasMore = false)
        val raw = try {
            proxy.drainEvents()
        } catch (error: RemoteException) {
            if (isTransactionTooLarge(error)) {
                NativeLog.w("drainEvents: transaction too large, keeping connection")
                return@withContext EventBatch(emptyList(), hasMore = false)
            }
            handleConnectionLost(proxy)
            return@withContext EventBatch(emptyList(), hasMore = false)
        } catch (error: Throwable) {
            if (isTransactionTooLarge(error)) {
                NativeLog.w("drainEvents: transaction too large, keeping connection")
            }
            return@withContext EventBatch(emptyList(), hasMore = false)
        }
        parseEventBatch(raw)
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
                    handleConnectionLost(proxy)
                } catch (_: Throwable) {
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

    override suspend fun setLastOpenedSessionId(id: String?) {
        preferences.setLastOpenedSessionId(id)
    }

    private fun isRouterFailurePayload(raw: String): Boolean {
        val root = runCatching {
            Json.parseToJsonElement(raw) as? JsonObject
        }.getOrNull() ?: return true
        return root["status"]?.jsonPrimitive?.contentOrNull == "error"
    }

    private fun handleConnectionLost(proxy: IAgentService) {
        if (service !== proxy) return
        service = null
        _disconnected.value = true
        connection?.let { conn -> runCatching { appContext.unbindService(conn) } }
        connection = null
    }

    /** Best-effort suspending stop: failures are swallowed, caller
     *  cancellation is not. */
    private suspend fun stopClientQuietly(client: RouterClient?) {
        try {
            client?.stop()
        } catch (error: CancellationException) {
            throw error
        } catch (_: Throwable) {
        }
    }

    private suspend fun cleanupLocked() = withContext(NonCancellable) {
        routerLifecycle++
        routerStartJob?.cancel()
        routerStartJob = null
        val proxy = service
        service = null
        runCatching { proxy?.shutdown() }
        connection?.let { conn -> runCatching { appContext.unbindService(conn) } }
        connection = null
        routerClient?.let { client ->
            stopClientQuietly(client)
            runCatching { client.unbind() }
        }
        routerClient = null
        if (serviceStarted) {
            serviceStarted = false
            runCatching { appContext.stopService(Intent(appContext, AgentService::class.java)) }
        }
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

    private companion object {
        const val CONNECT_TIMEOUT_MS = 10_000L
    }
}
