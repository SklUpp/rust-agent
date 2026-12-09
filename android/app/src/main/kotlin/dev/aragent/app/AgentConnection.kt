package dev.aragent.app

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.IBinder
import androidx.core.content.ContextCompat
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.router.RouterConfigFactory
import dev.aragent.core.data.router.RouterKeyStore
import dev.aragent.core.data.router.RuntimeConfig
import dev.aragent.core.data.router.openAiBaseUrl
import dev.aragent.core.data.router.routerBaseUrl
import dev.aragent.core.data.rpc.AgentBackend
import dev.aragent.core.nativebridge.AgentForegroundService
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
import org.json.JSONObject
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write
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
    private val _approvalMode = MutableStateFlow(
        uiPrefs.getString(PREF_APPROVAL_MODE, "yolo")?.takeIf { it in setOf("yolo", "write", "ask") } ?: "yolo",
    )
    val approvalMode: StateFlow<String> = _approvalMode.asStateFlow()
    private val _themeMode = MutableStateFlow(
        uiPrefs.getString(PREF_THEME_MODE, "system")?.takeIf { it in setOf("system", "dark", "light") } ?: "system",
    )
    val themeMode: StateFlow<String> = _themeMode.asStateFlow()

    private var frameJob: Job? = null
    private var bound = false
    private val bootstrapStarted = AtomicBoolean(false)
    private val sessionLock = Any()
    private val commandLock = ReentrantReadWriteLock()
    private var activeRuntimePath: String? = null
    private var runtimeGeneration: Long = 0L
    private var sessionEpoch: Long = 0L
    private val sessionIdsByWorkspace = ConcurrentHashMap<String, String>()
    @Volatile
    private var foregroundActive = false
    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName, service: IBinder) {
            val agent = service as? AgentForegroundService.AgentBinder ?: return
            AragentLog.i(AragentLog.TAG_APP, "AgentConnection.onServiceConnected")
            serviceBinder.value = agent
            _serviceConnected.value = true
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
            frameJob?.cancel()
        }
    }
    fun startService() {
        AragentLog.i(AragentLog.TAG_APP, "AgentConnection.startService")
        ContextCompat.startForegroundService(
            context,
            Intent(context, AgentForegroundService::class.java),
        )
    }

    fun stopAgent() {
        AragentLog.i(AragentLog.TAG_APP, "AgentConnection.stopAgent")
        _serviceConnected.value = false
        bound = false
        serviceBinder.value = null
        clearActiveRuntime()
        frameJob?.cancel()
        context.startService(
            Intent(context, AgentForegroundService::class.java)
                .setAction(AgentForegroundService.ACTION_STOP),
        )
    }

    fun startOrRestartAgent() {
        AragentLog.i(AragentLog.TAG_APP, "AgentConnection.startOrRestartAgent")
        _bootstrapError.value = null
        startService()
        bind()
        bootstrap()
    }
    fun bind() {
        if (bound) return
        AragentLog.i(AragentLog.TAG_APP, "AgentConnection.bind")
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

    fun routerConfigJson(): String = RouterConfigFactory.build(
        stateDir = File(context.filesDir, "router"),
        apiKey = keys.apiKey,
        managementSecret = keys.managementSecret,
    )

    fun dismissBootstrapError() {
        _bootstrapError.value = null
    }

    /** Starts the router (if needed) and the native runtime against the active workspace. */
    fun bootstrap() {
        if (!bootstrapStarted.compareAndSet(false, true)) return
        scope.launch(Dispatchers.IO) {
            try {
                lifecycleMutex.withLock {
                    val agent = awaitBinder() ?: return@withLock
                    startRuntimeFor(agent, _activeWorkspace.value)
                }
            } finally {
                bootstrapStarted.set(false)
            }
        }
    }

    /**
     * Re-initializes the runtime for a selected workspace. Serialized with
     * [bootstrap] so a workspace switch cannot race the initial startup.
     */
    fun switchWorkspace(workspace: File, forceRestart: Boolean = false) {
        AragentLog.i(AragentLog.TAG_APP, "AgentConnection.switchWorkspace -> ${workspace.name}")
        _activeWorkspace.value = workspace
        workspace.mkdirs()
        val targetPath = canonicalPathOf(workspace)
        scope.launch(Dispatchers.IO) {
            lifecycleMutex.withLock {
                val agent = serviceBinder.value ?: awaitBinder() ?: return@withLock
                val snap = snapshotRuntime()
                if (!forceRestart && snap.path == targetPath) {
                    AragentLog.i(AragentLog.TAG_APP, "switchWorkspace skipped: runtime already active in ${workspace.name}")
                    return@withLock
                }
                commandLock.write {
                    clearActiveRuntime()
                    if (snap.path != null) {
                        runCatching { agent.getState() }.getOrNull()?.let { prevState ->
                            extractSessionId(prevState)?.let { prevId ->
                                synchronized(sessionLock) {
                                    sessionIdsByWorkspace[snap.path] = prevId
                                }
                            }
                        }
                    }
                }
                runCatching { agent.shutdownRuntime() }
                delay(300)
                startRuntimeFor(agent, workspace)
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
    }

    private fun markActiveRuntime(targetPath: String): Long =
        synchronized(sessionLock) {
            activeRuntimePath = targetPath
            runtimeGeneration += 1L
            sessionEpoch += 1L
            runtimeGeneration
        }

    private suspend fun awaitBinder(): AgentForegroundService.AgentBinder? =
        withTimeoutOrNull(20_000) {
            serviceBinder.filterNotNull().first()
        } ?: run {
            AragentLog.e(AragentLog.TAG_APP, "AgentConnection.awaitBinder timed out")
            _bootstrapError.value = "Agent service did not start"
            null
        }

    private suspend fun startRuntimeFor(agent: AgentForegroundService.AgentBinder, workspace: File) {
        AragentLog.i(AragentLog.TAG_APP, "startRuntimeFor workspace=${workspace.name}")
        var baseUrl: String? = null
        for (attempt in 0 until ROUTER_RETRIES) {
            val status = runCatching { agent.routerStatus() }.getOrNull().orEmpty()
            baseUrl = routerBaseUrl(status)
            if (baseUrl == null) {
                val state = routerState(status)
                if (state != "starting" && state != "stopping") {
                    AragentLog.i(AragentLog.TAG_APP, "startRuntimeFor starting router attempt=$attempt state=$state")
                    runCatching { agent.startRouter(routerConfigJson()) }
                        .onFailure { AragentLog.w(AragentLog.TAG_APP, "startRouter threw", it) }
                }
            }
            if (baseUrl != null) break
            delay(500)
        }
        val resolved = baseUrl
        if (resolved == null) {
            AragentLog.e(AragentLog.TAG_APP, "startRuntimeFor failed: router did not become ready")
            _bootstrapError.value = "Router failed to start; check the Router tab"
            return
        }

        val targetPath = canonicalPathOf(workspace)
        val savedProvider = uiPrefs.getString(PREF_MODEL_PROVIDER, null)?.takeIf { it.isNotBlank() }
        val savedModel = uiPrefs.getString(PREF_MODEL_ID, null)?.takeIf { it.isNotBlank() }
        val savedThinking = uiPrefs.getString(PREF_THINKING_LEVEL, null)?.takeIf { it.isNotBlank() }
        val config = RuntimeConfig(
            workspaceDir = workspace.apply { mkdirs() }.absolutePath,
            configDir = configDir.apply { mkdirs() }.absolutePath,
            agentDb = File(configDir, "agent.db").absolutePath,
            sessionsDir = sessionsDir.apply { mkdirs() }.absolutePath,
            routerBaseUrl = openAiBaseUrl(resolved),
            apiKey = keys.apiKey,
            managementSecret = keys.managementSecret,
            routerStateDir = File(context.filesDir, "router").absolutePath,
            model = savedModel,
            provider = savedProvider,
            thinking = savedThinking,
            approvalMode = _approvalMode.value,
            sessionId = synchronized(sessionLock) { sessionIdsByWorkspace[targetPath] },
        )
        val result = runCatching { agent.startRuntime(config.toJson()) }.getOrElse { t ->
            AragentLog.e(AragentLog.TAG_APP, "startRuntime threw", t)
            "runtime initialization failed"
        }
        val ok = runCatching { JSONObject(result).optBoolean("ok") }.getOrDefault(false)
        if (!ok && !result.contains("already initialized", ignoreCase = true)) {
            val message = runCatching { JSONObject(result).optString("error") }.getOrNull()
                ?.takeIf { it.isNotBlank() }
                ?: result.take(200)
            AragentLog.e(AragentLog.TAG_APP, "startRuntime failed: $message")
            _bootstrapError.value = "Agent runtime failed: $message"
        } else {
            AragentLog.i(AragentLog.TAG_APP, "startRuntimeFor ready router=$resolved")
            val startedGen = markActiveRuntime(targetPath)
            runCatching { agent.getState() }.getOrNull()?.let { stateJson ->
                recordSessionId(targetPath, startedGen, expectedEpoch = null, stateJson)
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
        return commandLock.read {
            val binder = synchronized(sessionLock) {
                if (activeRuntimePath == null) {
                    null
                } else {
                    if (cmdType in SESSION_MUTATING_COMMANDS) {
                        sessionEpoch += 1L
                    }
                    serviceBinder.value
                }
            }
            binder?.sendCommand(commandJson) ?: NOT_BOUND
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
        if (mode !in setOf("system", "dark", "light")) return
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
            if (!frame.optBoolean("success", false)) return
            val command = frame.optString("command")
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
                            recordSessionId(
                                workspacePath,
                                genBefore,
                                expectedEpoch = if (command == "get_state") epochBefore else null,
                                stateJson,
                            )
                        }
                    }
                }
            }
        }
    }

    private fun recordSessionId(
        workspacePath: String,
        expectedGen: Long,
        expectedEpoch: Long?,
        stateJson: String,
    ) {
        val sessionId = extractSessionId(stateJson) ?: return
        synchronized(sessionLock) {
            if (runtimeGeneration == expectedGen &&
                activeRuntimePath == workspacePath &&
                (expectedEpoch == null || sessionEpoch == expectedEpoch)
            ) {
                sessionIdsByWorkspace[workspacePath] = sessionId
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
        val snap = snapshotRuntime()
        val raw = serviceBinder.value?.getState() ?: return NOT_BOUND
        if (snap.path != null) {
            recordSessionId(snap.path, snap.generation, expectedEpoch = snap.sessionEpoch, raw)
        }
        return raw
    }

    override fun getMessages(): String = serviceBinder.value?.getMessages() ?: NOT_BOUND

    override fun cancelTurn(): String = serviceBinder.value?.cancelTurn() ?: NOT_BOUND
    override fun listSessions(sessionsDir: String): String =
        serviceBinder.value?.listSessions(sessionsDir) ?: NOT_BOUND

    override fun deleteSession(sessionsDir: String, sessionId: String): String {
        synchronized(sessionLock) {
            sessionIdsByWorkspace.entries.removeIf { it.value == sessionId }
        }
        return serviceBinder.value?.deleteSession(sessionsDir, sessionId) ?: NOT_BOUND
    }

    override fun getSettingsCatalog(workspaceDir: String, configDir: String): String =
        serviceBinder.value?.getSettingsCatalog(workspaceDir, configDir) ?: NOT_BOUND

    override fun setSetting(
        workspaceDir: String,
        configDir: String,
        path: String,
        valueJson: String,
    ): String =
        serviceBinder.value?.setSetting(workspaceDir, configDir, path, valueJson) ?: NOT_BOUND

    override fun runBlobGc(sessionsDir: String, apply: Boolean): String =
        serviceBinder.value?.runBlobGc(sessionsDir, apply) ?: NOT_BOUND

    override fun moveSession(sessionsDir: String, sessionId: String, targetCwd: String): String =
        serviceBinder.value?.moveSession(sessionsDir, sessionId, targetCwd) ?: NOT_BOUND

    override fun exportSessionZip(sessionsDir: String, sessionId: String, outputPath: String): String =
        serviceBinder.value?.exportSessionZip(sessionsDir, sessionId, outputPath) ?: NOT_BOUND

    override fun startRuntime(configJson: String): String =
        serviceBinder.value?.startRuntime(configJson) ?: NOT_BOUND
    override fun routerStatus(): String =
        serviceBinder.value?.routerStatus() ?: """{"status":"stopped","error":"service not bound"}"""

    override fun startRouter(configJson: String): String =
        serviceBinder.value?.startRouter(configJson)
            ?: """{"status":"error","error":"service not bound"}"""

    override fun stopRouter(): Int = serviceBinder.value?.stopRouter() ?: -1

    private companion object {
        const val NOT_BOUND = """{"ok":false,"error":"agent service not bound"}"""
        const val ROUTER_RETRIES = 20
        const val PREF_MODEL_PROVIDER = "selected_model_provider"
        const val PREF_MODEL_ID = "selected_model_id"
        const val PREF_THINKING_LEVEL = "selected_thinking_level"
        const val PREF_APPROVAL_MODE = "approval_mode"
        const val PREF_THEME_MODE = "theme_mode"
        val SESSION_MUTATING_COMMANDS = setOf("switch_session", "new_session", "fork", "branch")
    }
}
