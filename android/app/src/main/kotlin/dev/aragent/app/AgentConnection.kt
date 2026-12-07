package dev.aragent.app

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.IBinder
import androidx.core.content.ContextCompat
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
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Binds `AgentForegroundService`, proxies its frames into one stable flow, and
 * bootstraps the router + native runtime once per process.
 */
class AgentConnection(private val context: Context) : AgentBackend {

    private val keys = RouterKeyStore.from(context)
    private val serviceBinder = MutableStateFlow<AgentForegroundService.AgentBinder?>(null)
    val binder: StateFlow<AgentForegroundService.AgentBinder?> = serviceBinder.asStateFlow()

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val proxyFrames = MutableSharedFlow<String>(
        replay = 64,
        extraBufferCapacity = 64,
        onBufferOverflow = kotlinx.coroutines.channels.BufferOverflow.DROP_OLDEST,
    )
    override val frames: SharedFlow<String> = proxyFrames.asSharedFlow()

    private var frameJob: Job? = null
    private var bound = false
    private val bootstrapStarted = AtomicBoolean(false)

    @Volatile
    private var foregroundActive = false

    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName, service: IBinder) {
            val agent = service as? AgentForegroundService.AgentBinder ?: return
            serviceBinder.value = agent
            frameJob?.cancel()
            frameJob = scope.launch {
                agent.frames.collect { frame -> proxyFrames.emit(frame) }
            }
            agent.setForegroundActive(foregroundActive)
        }

        override fun onServiceDisconnected(name: ComponentName) {
            serviceBinder.value = null
            frameJob?.cancel()
        }
    }

    fun startService() {
        ContextCompat.startForegroundService(
            context,
            Intent(context, AgentForegroundService::class.java),
        )
    }

    fun bind() {
        if (bound) return
        bound = context.bindService(
            Intent(context, AgentForegroundService::class.java),
            connection,
            Context.BIND_AUTO_CREATE,
        )
    }

    fun close() {
        frameJob?.cancel()
        if (bound) {
            runCatching { context.unbindService(connection) }
            bound = false
        }
        scope.cancel()
    }

    override fun setForegroundActive(active: Boolean) {
        foregroundActive = active
        serviceBinder.value?.setForegroundActive(active)
    }

    fun routerConfigJson(): String = RouterConfigFactory.build(
        stateDir = File(context.filesDir, "router"),
        apiKey = keys.apiKey,
        managementSecret = keys.managementSecret,
    )

    /** Starts the router (if needed) and the native runtime against a default workspace. */
    fun bootstrap(hostScope: CoroutineScope) {
        if (!bootstrapStarted.compareAndSet(false, true)) return
        hostScope.launch(Dispatchers.IO) {
            val agent = withTimeoutOrNull(20_000) {
                serviceBinder.filterNotNull().first()
            } ?: run {
                bootstrapStarted.set(false)
                return@launch
            }

            var baseUrl: String? = null
            for (attempt in 0 until ROUTER_RETRIES) {
                val status = runCatching { agent.routerStatus() }.getOrNull()
                baseUrl = routerBaseUrl(status.orEmpty())
                if (baseUrl == null) {
                    val started = runCatching { agent.startRouter(routerConfigJson()) }.getOrNull()
                    baseUrl = routerBaseUrl(started.orEmpty())
                }
                if (baseUrl != null) break
                kotlinx.coroutines.delay(500)
            }
            val resolved = baseUrl
            if (resolved == null) {
                bootstrapStarted.set(false)
                return@launch
            }

            val workspace = File(context.filesDir, "workspaces/default").apply { mkdirs() }
            val configDir = File(context.filesDir, "aragent").apply { mkdirs() }
            val config = RuntimeConfig(
                workspaceDir = workspace.absolutePath,
                configDir = configDir.absolutePath,
                routerBaseUrl = openAiBaseUrl(resolved),
                apiKey = keys.apiKey,
            )
            runCatching { agent.startRuntime(config.toJson()) }
        }
    }

    override fun sendCommand(commandJson: String): String =
        serviceBinder.value?.sendCommand(commandJson) ?: NOT_BOUND

    override fun getState(): String = serviceBinder.value?.getState() ?: NOT_BOUND

    override fun getMessages(): String = serviceBinder.value?.getMessages() ?: NOT_BOUND

    override fun cancelTurn(): String = serviceBinder.value?.cancelTurn() ?: NOT_BOUND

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
    }
}
