package dev.aragent.app

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.IBinder
import android.os.SystemClock
import androidx.core.content.ContextCompat
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.router.RouterKeyStore
import dev.aragent.core.data.router.RuntimeConfig
import dev.aragent.core.data.rpc.AgentBackend
import dev.aragent.core.nativebridge.AgentForegroundService
import dev.aragent.core.routerui.RouterConfigs
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.json.JSONObject
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write

/** Coarse runtime lifecycle, exposed so the UI can tell startup from a real failure. */
enum class ConnectionPhase { STOPPED, STARTING, READY }

/**
 * Resolves which workspace owns a session transition.
 *
 * `switch_session`/`fork`/`new_session` can target another project's session;
 * their response may not carry a cwd. Recording those under the currently
 * active runtime path would overwrite the previous workspace's saved session,
 * so an unknown cwd must skip recording and let `switchWorkspace` or a later
 * `get_state` claim the session explicitly.
 */
internal fun sessionWorkspaceKey(
    command: String,
    dataCwd: String?,
    activeWorkspacePath: String?,
): String? {
    val cwd = dataCwd?.trim()?.takeIf { it.isNotEmpty() }
    if (cwd != null) {
        return runCatching { File(cwd).canonicalPath }.getOrElse { File(cwd).absolutePath }
    }
    return when (command) {
        "get_state", "branch", "set_thinking_level" -> activeWorkspacePath
        else -> null
    }
}

/** Workspace that owns the session returned by `get_state`, if it is known. */
internal fun sessionStateRecordPath(
    stateJson: String,
    activeWorkspacePath: String?,
): String? {
    val cwd = sessionStateCwd(stateJson)
    return sessionWorkspaceKey("get_state", cwd, activeWorkspacePath)
}

/** Explicit `cwd` carried by a `get_state` payload, when present. */
internal fun sessionStateCwd(stateJson: String): String? = runCatching {
    Json.parseToJsonElement(stateJson)
        .jsonObject["cwd"]
        ?.jsonPrimitive
        ?.contentOrNull
        ?.trim()
        ?.takeIf { it.isNotEmpty() }
}.getOrNull()

/**
 * Workspace -> session-id ledger plus the ids whose workspace is still unknown.
 *
 * A cross-cwd `switch_session`/`fork` response does not carry a cwd. Until the
 * UI activates the new workspace, refreshes of the still-active old runtime
 * can observe the new session id; those refreshes must not attribute it to the
 * old workspace.
 */
internal class SessionOwnership {
    private val idsByWorkspace = mutableMapOf<String, String>()
    private val unattributed = mutableSetOf<String>()
    private var pendingTransitions = 0

    @Synchronized
    fun sessionIdFor(workspacePath: String?): String? =
        workspacePath?.let(idsByWorkspace::get)

    @Synchronized
    fun markUnattributed(sessionId: String?) {
        val id = sessionId?.trim()?.takeIf { it.isNotEmpty() } ?: return
        unattributed.add(id)
    }

    @Synchronized
    fun isUnattributed(sessionId: String): Boolean = sessionId in unattributed

    @Synchronized
    fun beginTransition() {
        pendingTransitions += 1
    }

    @Synchronized
    fun endTransition() {
        if (pendingTransitions > 0) pendingTransitions -= 1
    }

    @Synchronized
    fun clearPendingTransitions() {
        pendingTransitions = 0
    }

    @Synchronized
    fun hasPendingTransition(): Boolean = pendingTransitions > 0

    @Synchronized
    fun attribute(sessionId: String?, workspacePath: String?) {
        val id = sessionId?.trim()?.takeIf { it.isNotEmpty() } ?: return
        val path = workspacePath?.takeIf { it.isNotBlank() } ?: return
        unattributed.remove(id)
        idsByWorkspace[path] = id
    }

    /**
     * Records [sessionId] under [workspacePath]. With [explicitCwd] the caller
     * knows the session's own workspace; otherwise an id waiting for its
     * workspace must not be claimed as the active runtime's session.
     */
    @Synchronized
    fun record(
        workspacePath: String,
        sessionId: String,
        explicitCwd: Boolean,
    ): Boolean {
        if (!explicitCwd && (pendingTransitions > 0 || sessionId in unattributed)) return false
        val mappedElsewhere = idsByWorkspace.entries.any { entry ->
            entry.key != workspacePath && entry.value == sessionId
        }
        if (mappedElsewhere) return false
        idsByWorkspace[workspacePath] = sessionId
        if (explicitCwd) unattributed.remove(sessionId)
        return true
    }

    @Synchronized
    fun removeSession(sessionId: String) {
        idsByWorkspace.entries.removeIf { it.value == sessionId }
        unattributed.remove(sessionId)
    }
}

/**
 * Process-scoped binding to `AgentForegroundService`. Owned by
 * [AragentApplication] so rotation never tears down frames or ViewModels.
 */
class AgentConnection(private val context: Context) : AgentBackend {

    private val keys = RouterKeyStore.from(context)
    private val uiPrefs = context.getSharedPreferences("aragent_ui_prefs", Context.MODE_PRIVATE)
    private val serviceBinder = MutableStateFlow<AgentForegroundService.AgentBinder?>(null)
    val binder: StateFlow<AgentForegroundService.AgentBinder?> = serviceBinder.asStateFlow()

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val lifecycleMutex = Mutex()
    private val proxyFrames = MutableSharedFlow<String>(
        extraBufferCapacity = 128,
        onBufferOverflow = kotlinx.coroutines.channels.BufferOverflow.DROP_OLDEST,
    )
    override val frames: SharedFlow<String> = proxyFrames.asSharedFlow()

    private val _bootstrapError = MutableStateFlow<String?>(null)
    val bootstrapError: StateFlow<String?> = _bootstrapError.asStateFlow()

    private val defaultWorkspace = File(context.filesDir, "workspaces/default")
    private val configDir = File(context.filesDir, "aragent")
    val sessionsDir: File get() = File(configDir, "sessions")
    private val _activeWorkspace = MutableStateFlow(defaultWorkspace)
    val activeWorkspace: StateFlow<File> = _activeWorkspace.asStateFlow()
    private val _serviceConnected = MutableStateFlow(false)
    val serviceConnected: StateFlow<Boolean> = _serviceConnected.asStateFlow()
    private val _phase = MutableStateFlow(ConnectionPhase.STOPPED)
    val phase: StateFlow<ConnectionPhase> = _phase.asStateFlow()
    val isReady: Boolean get() = _phase.value == ConnectionPhase.READY
    private val _approvalMode = MutableStateFlow(
        uiPrefs.getString(PREF_APPROVAL_MODE, "yolo")?.takeIf { it in setOf("yolo", "write", "ask") } ?: "yolo",
    )
    val approvalMode: StateFlow<String> = _approvalMode.asStateFlow()
    private val _themeMode = MutableStateFlow(
        uiPrefs.getString(PREF_THEME_MODE, "system")
            ?.takeIf { it in setOf("system", "dark", "light", "dynamic") } ?: "system",
    )
    val themeMode: StateFlow<String> = _themeMode.asStateFlow()

    private var frameJob: Job? = null
    @Volatile
    private var bound = false
    private val bootstrapStarted = AtomicBoolean(false)
    private val pendingBootstrap = AtomicBoolean(false)
    private val sessionLock = Any()
    private val commandLock = ReentrantReadWriteLock()
    private var activeRuntimePath: String? = null
    private var runtimeGeneration: Long = 0L
    private var sessionEpoch: Long = 0L
    private val sessionOwnership = SessionOwnership()
    @Volatile
    private var foregroundActive = false
    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName, service: IBinder) {
            val agent = service as? AgentForegroundService.AgentBinder ?: return
            AragentLog.i(AragentLog.TAG_APP, "AgentConnection.onServiceConnected")
            bound = true
            serviceBinder.value = agent
            _serviceConnected.value = true
            if (_phase.value != ConnectionPhase.READY) _phase.value = ConnectionPhase.STARTING
            frameJob?.cancel()
            frameJob = scope.launch {
                agent.frames.collect { frame ->
                    trackFrameState(frame)
                    proxyFrames.emit(frame)
                }
            }
            agent.setForegroundActive(foregroundActive)
            proxyFrames.tryEmit("""{"type":"ready"}""")
        }

        override fun onServiceDisconnected(name: ComponentName) {
            AragentLog.w(AragentLog.TAG_APP, "AgentConnection.onServiceDisconnected")
            bound = false
            _serviceConnected.value = false
            serviceBinder.value = null
            clearActiveRuntime()
            synchronized(sessionLock) { sessionOwnership.clearPendingTransitions() }
            _phase.value = ConnectionPhase.STOPPED
            frameJob?.cancel()
            frameJob = null
        }
    }
    fun startService() {
        AragentLog.i(AragentLog.TAG_APP, "AgentConnection.startService")
        if (_phase.value != ConnectionPhase.READY) _phase.value = ConnectionPhase.STARTING
        ContextCompat.startForegroundService(
            context,
            Intent(context, AgentForegroundService::class.java),
        )
    }

    /**
     * Stops the runtime and releases the binder. The next [startOrRestartAgent]
     * (or [bind]) re-establishes the binding from scratch, so a stop never
     * leaves a stale `bound` flag or a dead frame collector behind.
     */
    fun stopAgent() {
        AragentLog.i(AragentLog.TAG_APP, "AgentConnection.stopAgent")
        pendingBootstrap.set(false)
        synchronized(sessionLock) { sessionOwnership.clearPendingTransitions() }
        _serviceConnected.value = false
        serviceBinder.value = null
        frameJob?.cancel()
        frameJob = null
        clearActiveRuntime()
        _phase.value = ConnectionPhase.STOPPED
        val wasBound = bound
        bound = false
        if (wasBound) {
            runCatching { context.unbindService(connection) }
                .onFailure { AragentLog.w(AragentLog.TAG_APP, "unbindService failed", it) }
        }
        runCatching {
            context.startService(
                Intent(context, AgentForegroundService::class.java)
                    .setAction(AgentForegroundService.ACTION_STOP),
            )
        }.onFailure { AragentLog.w(AragentLog.TAG_APP, "stop service failed", it) }
    }

    fun startOrRestartAgent() {
        AragentLog.i(AragentLog.TAG_APP, "AgentConnection.startOrRestartAgent")
        _bootstrapError.value = null
        _phase.value = ConnectionPhase.STARTING
        startService()
        bind()
        bootstrap()
    }
    fun bind() {
        if (bound) return
        AragentLog.i(AragentLog.TAG_APP, "AgentConnection.bind")
        if (_phase.value != ConnectionPhase.READY) _phase.value = ConnectionPhase.STARTING
        bound = context.bindService(
            Intent(context, AgentForegroundService::class.java),
            connection,
            Context.BIND_AUTO_CREATE,
        )
    }

    override fun setForegroundActive(active: Boolean) {
        foregroundActive = active
        serviceBinder.value?.setForegroundActive(active)
    }

    fun managementSecret(): String = keys.managementSecret

    fun routerConfigJson(): String = RouterConfigs.build(
        stateDir = File(context.filesDir, "router"),
        apiKey = keys.apiKey,
        managementSecret = keys.managementSecret,
        port = 8199,
    )

    fun dismissBootstrapError() {
        _bootstrapError.value = null
    }

    /** Starts the router (if needed) and the native runtime against the active workspace. */
    fun bootstrap() {
        if (!bootstrapStarted.compareAndSet(false, true)) {
            // A newer request arrived while a start is in flight; run it after
            // the current one settles instead of dropping it.
            pendingBootstrap.set(true)
            return
        }
        if (_phase.value != ConnectionPhase.READY) _phase.value = ConnectionPhase.STARTING
        scope.launch(Dispatchers.IO) {
            val intentGeneration = snapshotRuntime().generation
            try {
                lifecycleMutex.withLock {
                    val agent = awaitBinder() ?: return@withLock
                    startRuntimeFor(agent, _activeWorkspace.value, intentGeneration)
                }
            } finally {
                bootstrapStarted.set(false)
                // Retry a request queued during flight even after STOPPED:
                // dropping it latched the router unreachable after a cold
                // start that exhausted retries (user QA). One-shot flag,
                // so this cannot spin: bootstrap() re-runs only if a new
                // request arrives during the next flight.
                if (pendingBootstrap.getAndSet(false)) {
                    bootstrap()
                }
            }
        }
    }

    /**
     * Attributes a session to the workspace the UI just activated. This also
     * resolves a session that was held unattributed because its transition
     * response carried no cwd.
     */
    fun attributeSession(sessionId: String?, cwd: String?) {
        val path = cwd?.trim()?.takeIf { it.isNotEmpty() }?.let {
            canonicalPathOf(File(it))
        } ?: return
        synchronized(sessionLock) { sessionOwnership.attribute(sessionId, path) }
    }

    /**
     * Re-initializes the runtime for a selected workspace. Serialized with
     * [bootstrap] so a workspace switch cannot race the initial startup.
     */
    fun switchWorkspace(
        workspace: File,
        forceRestart: Boolean = false,
        sessionId: String? = null,
        recordPreviousSession: Boolean = true,
    ) {
        AragentLog.i(AragentLog.TAG_APP, "AgentConnection.switchWorkspace -> ${workspace.name}")
        _activeWorkspace.value = workspace
        workspace.mkdirs()
        val targetPath = canonicalPathOf(workspace)
        if (sessionId != null) {
            synchronized(sessionLock) { sessionOwnership.attribute(sessionId, targetPath) }
        }
        scope.launch(Dispatchers.IO) {
            lifecycleMutex.withLock {
                val agent = serviceBinder.value ?: awaitBinder() ?: return@withLock
                val snap = snapshotRuntime()
                if (!forceRestart && snap.path == targetPath) {
                    AragentLog.i(AragentLog.TAG_APP, "switchWorkspace skipped: runtime already active in ${workspace.name}")
                    return@withLock
                }
                _phase.value = ConnectionPhase.STARTING
                val intentGeneration = commandLock.write {
                    clearActiveRuntime()
                    if (recordPreviousSession && snap.path != null) {
                        runCatching { agent.getState() }.getOrNull()?.let { prevState ->
                            extractSessionId(prevState)?.let { prevId ->
                                synchronized(sessionLock) {
                                    sessionOwnership.record(
                                        workspacePath = snap.path,
                                        sessionId = prevId,
                                        explicitCwd = true,
                                    )
                                }
                            }
                        }
                    }
                    snapshotRuntime().generation
                }
                runCatching { agent.shutdownRuntime() }
                delay(300)
                startRuntimeFor(agent, workspace, intentGeneration)
            }
        }
    }

    private fun canonicalPathOf(dir: File): String =
        runCatching { dir.canonicalPath }.getOrElse { dir.absolutePath }

    private data class RuntimeSnapshot(val generation: Long, val sessionEpoch: Long, val path: String?)

    private fun snapshotRuntime(): RuntimeSnapshot =
        synchronized(sessionLock) { RuntimeSnapshot(runtimeGeneration, sessionEpoch, activeRuntimePath) }

    private fun clearActiveRuntime() {
        synchronized(sessionLock) {
            activeRuntimePath = null
            runtimeGeneration += 1L
            sessionEpoch += 1L
        }
        if (_phase.value != ConnectionPhase.STOPPED) _phase.value = ConnectionPhase.STARTING
    }

    private fun markActiveRuntime(targetPath: String): Long {
        val generation = synchronized(sessionLock) {
            activeRuntimePath = targetPath
            runtimeGeneration += 1L
            sessionEpoch += 1L
            runtimeGeneration
        }
        _phase.value = ConnectionPhase.READY
        return generation
    }

    private suspend fun awaitBinder(): AgentForegroundService.AgentBinder? =
        withTimeoutOrNull(20_000) {
            serviceBinder.filterNotNull().first()
        } ?: run {
            AragentLog.e(AragentLog.TAG_APP, "AgentConnection.awaitBinder timed out")
            _bootstrapError.value = "Agent service did not start"
            _phase.value = ConnectionPhase.STOPPED
            null
        }

    /**
     * Waits for the binder (and, for runtime commands, a live runtime) instead
     * of failing immediately during startup. Returns null only when startup is
     * not in progress or the timeout expired.
     */
    private fun awaitBackend(
        requireRuntime: Boolean,
        timeoutMs: Long = READY_TIMEOUT_MS,
    ): AgentForegroundService.AgentBinder? {
        fun snapshot(): AgentForegroundService.AgentBinder? {
            val binder = serviceBinder.value ?: return null
            return if (!requireRuntime || _phase.value == ConnectionPhase.READY) binder else null
        }
        snapshot()?.let { return it }
        if (_phase.value == ConnectionPhase.STOPPED && !bootstrapStarted.get()) {
            return null
        }
        val deadline = SystemClock.elapsedRealtime() + timeoutMs
        while (SystemClock.elapsedRealtime() < deadline) {
            snapshot()?.let { return it }
            if (_phase.value == ConnectionPhase.STOPPED && !bootstrapStarted.get()) {
                return null
            }
            try {
                Thread.sleep(READY_POLL_MS)
            } catch (interrupted: InterruptedException) {
                Thread.currentThread().interrupt()
                return null
            }
        }
        AragentLog.w(AragentLog.TAG_APP, "awaitBackend timed out requireRuntime=$requireRuntime")
        return null
    }

    private fun unavailableEnvelope(): String = when {
        _phase.value == ConnectionPhase.STARTING || bootstrapStarted.get() ->
            """{"ok":false,"error":"agent starting...","retryable":true}"""
        bound && serviceBinder.value != null ->
            """{"ok":false,"error":"agent runtime unavailable"}"""
        else -> NOT_BOUND
    }

    private suspend fun startRuntimeFor(
        agent: AgentForegroundService.AgentBinder,
        workspace: File,
        intentGeneration: Long,
    ) {
        AragentLog.i(AragentLog.TAG_APP, "startRuntimeFor workspace=${workspace.name}")
        if (snapshotRuntime().generation != intentGeneration) {
            // stopAgent()/switchWorkspace() superseded this start while it waited
            // for the binder or the lifecycle mutex.
            AragentLog.w(AragentLog.TAG_APP, "startRuntimeFor superseded; skipping")
            return
        }
        val targetPath = canonicalPathOf(workspace)
        if (snapshotRuntime().path == targetPath && _phase.value == ConnectionPhase.READY) {
            // A queued bootstrap for a workspace already live must not initialize
            // a second runtime in the same process (JNI answers "already initialized").
            AragentLog.i(AragentLog.TAG_APP, "startRuntimeFor skipped: runtime already live")
            _bootstrapError.value = null
            proxyFrames.tryEmit("""{"type":"ready"}""")
            return
        }
        var baseUrl: String? = null
        var identityVerified = false
        for (attempt in 0 until ROUTER_RETRIES) {
            val status = runCatching { agent.routerStatus() }.getOrNull().orEmpty()
            baseUrl = RouterConfigs.baseUrl(status)
            if (baseUrl == null) {
                val state = routerState(status)
                if (state != "starting" && state != "stopping") {
                    AragentLog.i(AragentLog.TAG_APP, "startRuntimeFor starting router attempt=$attempt state=$state")
                    runCatching { agent.startRouter(routerConfigJson()) }
                        .onFailure { AragentLog.w(AragentLog.TAG_APP, "startRouter threw", it) }
                }
            } else if (!identityVerified) {
                // Re-auth verification (user decision: keep the secret,
                // harden re-auth): a router that survived this process
                // (separate :router process) may hold the previous
                // secret after Keystore-key loss regenerated ours. The
                // engine still works (apiKey union-merged in Go) but the
                // panel sends the new secret against the old one -> 401
                // forever. Probe identity once per bootstrap: identical
                // config returns status; a different one is rejected,
                // which is the desync signal -> restart with ours.
                val probe = runCatching { agent.startRouter(routerConfigJson()) }
                probe.onFailure { AragentLog.w(AragentLog.TAG_APP, "startRuntimeFor identity probe threw; retrying next attempt", it) }
                val probeBody = probe.getOrNull().orEmpty()
                when {
                    // Definitive desync signal (errorPayload): restart with
                    // our config; identity stays unverified until a later
                    // probe returns the live running payload.
                    probeBody.contains("different configuration") -> {
                        AragentLog.w(AragentLog.TAG_APP, "startRuntimeFor restarting router: live config differs (secret desync)")
                        runCatching { agent.stopRouter() }
                        runCatching { agent.startRouter(routerConfigJson()) }
                            .onFailure { AragentLog.w(AragentLog.TAG_APP, "startRouter after desync restart threw", it) }
                        baseUrl = null
                    }
                    // Verified only on the actual running status payload
                    // (statusLocked) — never on starting/stopping, empty or
                    // timeout bodies, which stay inconclusive and retry.
                    probeBody.contains(""""status":"running"""") -> identityVerified = true
                    else -> baseUrl = null
                }
            }
            if (baseUrl != null) break
            delay(500)
        }
        val resolved = baseUrl
        if (resolved == null) {
            AragentLog.e(AragentLog.TAG_APP, "startRuntimeFor failed: router did not become ready")
            _bootstrapError.value = "Router failed to start; check the Router tab"
            _phase.value = ConnectionPhase.STOPPED
            return
        }

        val savedProvider = uiPrefs.getString(PREF_MODEL_PROVIDER, null)?.takeIf { it.isNotBlank() }
        val savedModel = uiPrefs.getString(PREF_MODEL_ID, null)?.takeIf { it.isNotBlank() }
        val savedThinking = uiPrefs.getString(PREF_THINKING_LEVEL, null)?.takeIf { it.isNotBlank() }
        val config = RuntimeConfig(
            workspaceDir = workspace.apply { mkdirs() }.absolutePath,
            configDir = configDir.apply { mkdirs() }.absolutePath,
            agentDb = File(configDir, "agent.db").absolutePath,
            sessionsDir = sessionsDir.apply { mkdirs() }.absolutePath,
            logDir = File(context.filesDir, "logs").absolutePath,
            routerBaseUrl = RouterConfigs.openAiBaseUrl(resolved),
            apiKey = keys.apiKey,
            managementSecret = keys.managementSecret,
            routerStateDir = File(context.filesDir, "router").absolutePath,
            model = savedModel,
            provider = savedProvider,
            thinking = savedThinking,
            approvalMode = _approvalMode.value,
            sessionId = synchronized(sessionLock) { sessionOwnership.sessionIdFor(targetPath) },
        )
        val result = runCatching { agent.startRuntime(config.toJson()) }.getOrElse { t ->
            AragentLog.e(AragentLog.TAG_APP, "startRuntime threw", t)
            "runtime initialization failed"
        }
        val ok = runCatching { JSONObject(result).optBoolean("ok") }.getOrDefault(false)
        val alreadyInitialized = result.contains("already initialized", ignoreCase = true)
        if (!ok && !alreadyInitialized) {
            val message = runCatching { JSONObject(result).optString("error") }.getOrNull()
                ?.takeIf { it.isNotBlank() }
                ?: result.take(200)
            AragentLog.e(AragentLog.TAG_APP, "startRuntime failed: $message")
            _bootstrapError.value = "Agent runtime failed: $message"
            _phase.value = ConnectionPhase.STOPPED
        } else {
            if (snapshotRuntime().generation != intentGeneration ||
                _phase.value == ConnectionPhase.STOPPED
            ) {
                // stopAgent() raced this start: do not resurrect the runtime we
                // just tore down, and leave the session id untouched.
                AragentLog.w(AragentLog.TAG_APP, "startRuntimeFor finished after stop; shutting down")
                runCatching { agent.shutdownRuntime() }
                return
            }
            AragentLog.i(
                AragentLog.TAG_APP,
                "startRuntimeFor ready router=$resolved alreadyInitialized=$alreadyInitialized",
            )
            val startedGen = markActiveRuntime(targetPath)
            runCatching { agent.getState() }.getOrNull()?.let { stateJson ->
                recordSessionId(
                    targetPath,
                    startedGen,
                    expectedEpoch = null,
                    stateJson = stateJson,
                    explicitCwd = true,
                )
            }
            _bootstrapError.value = null
            proxyFrames.tryEmit("""{"type":"ready"}""")
        }
    }

    private fun routerState(statusJson: String): String? =
        runCatching { JSONObject(statusJson).optString("status").takeIf { it.isNotBlank() } }
            .getOrNull()

    override fun sendCommand(commandJson: String): String {
        val cmdType = runCatching { JSONObject(commandJson).optString("type") }.getOrDefault("")
        val binder = awaitBackend(requireRuntime = true) ?: return unavailableEnvelope()
        return commandLock.read {
            val transition = cmdType == "switch_session" || cmdType == "fork"
            synchronized(sessionLock) {
                if (cmdType in SESSION_MUTATING_COMMANDS) {
                    sessionEpoch += 1L
                }
                if (transition) sessionOwnership.beginTransition()
            }
            val result = try {
                binder.sendCommand(commandJson)
            } catch (t: Throwable) {
                if (transition) {
                    synchronized(sessionLock) { sessionOwnership.endTransition() }
                }
                throw t
            }
            if (transition &&
                !runCatching { JSONObject(result).optBoolean("ok") }.getOrDefault(false)
            ) {
                synchronized(sessionLock) { sessionOwnership.endTransition() }
            }
            result
        }
    }
    fun setApprovalMode(mode: String) {
        if (mode !in setOf("yolo", "write", "ask")) return
        if (_approvalMode.value == mode) return
        _approvalMode.value = mode
        uiPrefs.edit().putString(PREF_APPROVAL_MODE, mode).apply()
        AragentLog.i(AragentLog.TAG_APP, "setApprovalMode=$mode")
        if (serviceBinder.value != null) {
            switchWorkspace(_activeWorkspace.value, forceRestart = true)
        }
    }
    fun setThemeMode(mode: String) {
        if (mode !in setOf("system", "dark", "light", "dynamic")) return
        if (_themeMode.value == mode) return
        _themeMode.value = mode
        uiPrefs.edit().putString(PREF_THEME_MODE, mode).apply()
    }

    fun runtimeDiagnostics(): Map<String, String> = linkedMapOf(
        "workspace" to _activeWorkspace.value.absolutePath,
        "approvalMode" to _approvalMode.value,
        "filesDir" to context.filesDir.absolutePath,
        "binDir" to File(context.filesDir, "bin").absolutePath,
        "prefixDir" to File(context.filesDir, "usr").absolutePath,
        "nativeLibDir" to (context.applicationInfo.nativeLibraryDir ?: "<none>"),
        "sessionsDir" to sessionsDir.absolutePath,
        "PATH" to (android.system.Os.getenv("PATH") ?: "<unset until runtime starts>"),
    )
    private fun trackFrameState(frameJson: String) {
        runCatching {
            val frame = JSONObject(frameJson)
            if (frame.optString("type") != "response") return
            val command = frame.optString("command")
            val transition = command == "switch_session" || command == "fork"
            try {
            if (!frame.optBoolean("success", false)) return
            val data = frame.optJSONObject("data")
            if ((command == "set_model" || command == "cycle_model") && data != null) {
                val modelObj = data.optJSONObject("model") ?: data
                val provider = modelObj.optString("provider").trim()
                val modelId = modelObj.optString("id").ifBlank { modelObj.optString("modelId") }.trim()
                if (provider.isNotEmpty() && modelId.isNotEmpty()) {
                    uiPrefs.edit()
                        .putString(PREF_MODEL_PROVIDER, provider)
                        .putString(PREF_MODEL_ID, modelId)
                        .apply()
                }
                if (command == "cycle_model") {
                    val cycledThinking = if (data.isNull("thinkingLevel")) {
                        ""
                    } else {
                        data.optString("thinkingLevel").trim()
                    }
                    if (cycledThinking.isNotEmpty() && cycledThinking != "auto") {
                        uiPrefs.edit().putString(PREF_THINKING_LEVEL, cycledThinking).apply()
                    } else {
                        uiPrefs.edit().remove(PREF_THINKING_LEVEL).apply()
                    }
                }
            }
            if (command == "cycle_thinking_level" && data != null) {
                val rawLevel = when {
                    !data.isNull("level") -> data.optString("level")
                    !data.isNull("thinkingLevel") -> data.optString("thinkingLevel")
                    else -> ""
                }.trim()
                if (rawLevel.isNotEmpty() && rawLevel != "auto") {
                    uiPrefs.edit().putString(PREF_THINKING_LEVEL, rawLevel).apply()
                } else {
                    uiPrefs.edit().remove(PREF_THINKING_LEVEL).apply()
                }
            }
            if (command in setOf("get_state", "switch_session", "new_session", "fork", "branch", "set_thinking_level")) {
                val (genBefore, epochBefore, workspacePath) = synchronized(sessionLock) {
                    val path = activeRuntimePath
                    if (path != null && command != "get_state" && command != "set_thinking_level") {
                        sessionEpoch += 1L
                    }
                    Triple(runtimeGeneration, sessionEpoch, path)
                }
                if (workspacePath != null) {
                    serviceBinder.value?.getState()?.let { stateJson ->
                        if (command == "set_thinking_level") {
                            runCatching { JSONObject(stateJson) }.getOrNull()?.let { state ->
                                if (state.optBoolean("ok", true)) {
                                    val level = if (state.isNull("thinkingLevel")) {
                                        ""
                                    } else {
                                        state.optString("thinkingLevel").trim()
                                    }
                                    if (level.isNotEmpty() && level != "auto") {
                                        uiPrefs.edit().putString(PREF_THINKING_LEVEL, level).apply()
                                    } else {
                                        uiPrefs.edit().remove(PREF_THINKING_LEVEL).apply()
                                    }
                                }
                            }
                        }
                        if (command != "set_thinking_level") {
                            val dataCwd = data?.optString("cwd")
                                ?.trim()
                                ?.takeIf { it.isNotEmpty() }
                            val recordPath = sessionWorkspaceKey(command, dataCwd, workspacePath)
                            if (recordPath != null) {
                                recordSessionId(
                                    recordPath,
                                    genBefore,
                                    expectedEpoch = if (command == "get_state") epochBefore else null,
                                    stateJson = stateJson,
                                    allowInactiveWorkspace = recordPath != workspacePath,
                                    explicitCwd = dataCwd != null,
                                )
                            } else if (command == "switch_session" || command == "fork") {
                                val newSessionId = data?.optString("sessionId")
                                    ?.trim()
                                    ?.takeIf { it.isNotEmpty() }
                                    ?: extractSessionId(stateJson)
                                if (newSessionId != null) {
                                    synchronized(sessionLock) {
                                        if (runtimeGeneration == genBefore &&
                                            activeRuntimePath == workspacePath
                                        ) {
                                            sessionOwnership.markUnattributed(newSessionId)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            } finally {
                if (transition) {
                    synchronized(sessionLock) { sessionOwnership.endTransition() }
                }
            }
        }
    }

    private fun recordSessionId(
        workspacePath: String,
        expectedGen: Long,
        expectedEpoch: Long?,
        stateJson: String,
        allowInactiveWorkspace: Boolean = false,
        explicitCwd: Boolean = false,
    ) {
        val sessionId = extractSessionId(stateJson) ?: return
        synchronized(sessionLock) {
            if (runtimeGeneration == expectedGen &&
                (allowInactiveWorkspace || activeRuntimePath == workspacePath) &&
                (expectedEpoch == null || sessionEpoch == expectedEpoch) &&
                sessionOwnership.record(workspacePath, sessionId, explicitCwd)
            ) {
                if (expectedEpoch == null) {
                    sessionEpoch += 1L
                }
            }
        }
    }

    private fun extractSessionId(stateJson: String): String? {
        val state = runCatching { JSONObject(stateJson) }.getOrNull() ?: return null
        if (!state.optBoolean("ok", true)) return null
        return state.optString("sessionId").trim().takeIf { it.isNotEmpty() }
    }
    override fun getState(): String {
        val binder = awaitBackend(requireRuntime = true) ?: return unavailableEnvelope()
        val snap = snapshotRuntime()
        val raw = binder.getState()
        val activePath = snap.path
        if (activePath != null) {
            val stateCwd = sessionStateCwd(raw)
            val recordPath = sessionStateRecordPath(raw, activePath)
            if (recordPath != null) {
                recordSessionId(
                    recordPath,
                    snap.generation,
                    expectedEpoch = snap.sessionEpoch,
                    stateJson = raw,
                    allowInactiveWorkspace = recordPath != activePath,
                    explicitCwd = stateCwd != null,
                )
            }
        }
        return raw
    }

    override fun getMessages(): String =
        awaitBackend(requireRuntime = true)?.getMessages() ?: unavailableEnvelope()

    override fun cancelTurn(): String =
        awaitBackend(requireRuntime = true)?.cancelTurn() ?: unavailableEnvelope()

    override fun listSessions(sessionsDir: String): String =
        awaitBackend(requireRuntime = false)?.listSessions(sessionsDir) ?: unavailableEnvelope()

    override fun deleteSession(sessionsDir: String, sessionId: String): String {
        val binder = awaitBackend(requireRuntime = false) ?: return unavailableEnvelope()
        synchronized(sessionLock) { sessionOwnership.removeSession(sessionId) }
        return binder.deleteSession(sessionsDir, sessionId)
    }

    override fun getSettingsCatalog(workspaceDir: String, configDir: String): String =
        awaitBackend(requireRuntime = false)?.getSettingsCatalog(workspaceDir, configDir)
            ?: unavailableEnvelope()

    override fun setSetting(
        workspaceDir: String,
        configDir: String,
        path: String,
        valueJson: String,
    ): String =
        awaitBackend(requireRuntime = false)
            ?.setSetting(workspaceDir, configDir, path, valueJson)
            ?: unavailableEnvelope()

    override fun runBlobGc(sessionsDir: String, apply: Boolean): String =
        awaitBackend(requireRuntime = false)?.runBlobGc(sessionsDir, apply) ?: unavailableEnvelope()

    override fun moveSession(sessionsDir: String, sessionId: String, targetCwd: String): String =
        awaitBackend(requireRuntime = false)?.moveSession(sessionsDir, sessionId, targetCwd)
            ?: unavailableEnvelope()

    override fun exportSessionZip(sessionsDir: String, sessionId: String, outputPath: String): String =
        awaitBackend(requireRuntime = false)?.exportSessionZip(sessionsDir, sessionId, outputPath)
            ?: unavailableEnvelope()

    override fun startRuntime(configJson: String): String =
        serviceBinder.value?.startRuntime(configJson) ?: NOT_BOUND
    override fun routerStatus(): String =
        awaitBackend(requireRuntime = false)?.routerStatus()
            ?: """{"status":"stopped","error":"service not bound"}"""

    override fun startRouter(configJson: String): String =
        awaitBackend(requireRuntime = false)?.startRouter(configJson)
            ?: """{"status":"error","error":"service not bound"}"""

    override fun stopRouter(): Int =
        awaitBackend(requireRuntime = false)?.stopRouter() ?: -1

    private companion object {
        const val NOT_BOUND = """{"ok":false,"error":"agent service not bound"}"""
        const val ROUTER_RETRIES = 20
        const val READY_TIMEOUT_MS = 20_000L
        const val READY_POLL_MS = 100L
        const val PREF_MODEL_PROVIDER = "selected_model_provider"
        const val PREF_MODEL_ID = "selected_model_id"
        const val PREF_THINKING_LEVEL = "selected_thinking_level"
        const val PREF_APPROVAL_MODE = "approval_mode"
        const val PREF_THEME_MODE = "theme_mode"
        val SESSION_MUTATING_COMMANDS = setOf("switch_session", "new_session", "fork", "branch")
    }
}
