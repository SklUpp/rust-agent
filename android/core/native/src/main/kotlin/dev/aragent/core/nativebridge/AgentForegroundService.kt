package dev.aragent.core.nativebridge

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Binder
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import java.io.File
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Foreground owner of the agent runtime (`libaragent.so`) and client of the
 * bound `:router` Messenger service. Runs as `specialUse` on API 34+ and falls
 * back to a plain foreground service on API 26-33.
 */
class AgentForegroundService : Service() {

    inner class AgentBinder : Binder() {
        val frames: SharedFlow<String> get() = AragentJni.frames

        fun sendCommand(commandJson: String): String =
            if (AragentJni.isLoaded) AragentJni.sendCommand(commandJson) else NOT_READY

        fun getState(): String =
            if (AragentJni.isLoaded) AragentJni.getState() else NOT_READY

        fun getMessages(): String =
            if (AragentJni.isLoaded) AragentJni.getMessages() else NOT_READY

        fun setForegroundActive(active: Boolean) {
            pendingForegroundActive = active
            if (AragentJni.isLoaded) AragentJni.setForegroundActive(active)
        }

        fun cancelTurn(): String {
            NativeLog.i("AgentBinder.cancelTurn loaded=${AragentJni.isLoaded}")
            return if (AragentJni.isLoaded) AragentJni.cancelTurn() else NOT_READY
        }

        fun listSessions(sessionsDir: String): String =
            if (AragentJni.isLoaded) AragentJni.listSessions(sessionsDir) else NOT_READY

        fun deleteSession(sessionsDir: String, sessionId: String): String =
            if (AragentJni.isLoaded) AragentJni.deleteSession(sessionsDir, sessionId) else NOT_READY

        fun getSettingsCatalog(workspaceDir: String, configDir: String): String =
            if (AragentJni.isLoaded) {
                AragentJni.getSettingsCatalog(workspaceDir, configDir)
            } else {
                NOT_READY
            }

        fun setSetting(
            workspaceDir: String,
            configDir: String,
            path: String,
            valueJson: String,
        ): String =
            if (AragentJni.isLoaded) {
                AragentJni.setSetting(workspaceDir, configDir, path, valueJson)
            } else {
                NOT_READY
            }

        fun runBlobGc(sessionsDir: String, apply: Boolean): String =
            if (AragentJni.isLoaded) AragentJni.runBlobGc(sessionsDir, apply) else NOT_READY

        fun moveSession(sessionsDir: String, sessionId: String, targetCwd: String): String =
            if (AragentJni.isLoaded) {
                AragentJni.moveSession(sessionsDir, sessionId, targetCwd)
            } else {
                NOT_READY
            }

        fun exportSessionZip(sessionsDir: String, sessionId: String, outputPath: String): String =
            if (AragentJni.isLoaded) {
                AragentJni.exportSessionZip(sessionsDir, sessionId, outputPath)
            } else {
                NOT_READY
            }

        /** Blocking: call from a background thread. Returns the native result JSON. */
        fun startRuntime(configJson: String): String = runCatching {
            AragentJni.initialize(this@AgentForegroundService)
            val result = AragentJni.startRuntime(configJson)
            runtimeStarted = isRuntimeRunning(result)
            if (runtimeStarted) {
                AragentJni.setForegroundActive(pendingForegroundActive)
            }
            result
        }.getOrElse { t ->
            NativeLog.e("AgentBinder.startRuntime failed", t)
            NOT_READY
        }

        /**
         * Blocking binder facade over the suspending [RouterClient]:
         * binder callers are already on background threads, so the
         * suspend call is bridged with [runBlocking] at this boundary.
         * Do not call from the main thread.
         */
        fun startRouter(configJson: String): String = runBlocking { routerClient.start(configJson) }

        fun routerStatus(): String = runBlocking { routerClient.status() }

        /** Blocking: call from a background thread. */
        fun stopRouter(): Int = runBlocking { routerClient.stop() }

        /** Blocking: call from a background thread. */
        fun shutdownRuntime() {
            if (!AragentJni.isLoaded) return
            NativeLog.i("AgentBinder.shutdownRuntime")
            runtimeStarted = false
            runCatching { AragentJni.shutdownRuntime() }
                .onFailure { NativeLog.e("AgentBinder.shutdownRuntime failed", it) }
        }
    }

    private val binder = AgentBinder()
    private val workExecutor: ExecutorService = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "agent-worker").apply { isDaemon = true }
    }
    private val foregroundStarted = AtomicBoolean(false)
    private val routerClient = RouterClient(this)

    private var pendingRouterConfig: String? = null

    @Volatile
    private var pendingForegroundActive = false

    @Volatile
    private var runtimeStarted = false

    override fun onCreate() {
        super.onCreate()
        NativeLog.init(File(filesDir, "logs/native.log"))
        NativeLog.i("AgentForegroundService.onCreate pid=${android.os.Process.myPid()}")
        createNotificationChannel()
        routerClient.onConnected = { maybeStartRouter() }
        routerClient.bind()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        NativeLog.i("AgentForegroundService.onStartCommand action=${intent?.action} startId=$startId")
        if (intent?.action == ACTION_STOP) {
            stopAgent()
            return START_NOT_STICKY
        }
        startForegroundCompat(buildNotification("Agent ready"))
        intent?.getStringExtra(EXTRA_ROUTER_CONFIG)?.let { config ->
            pendingRouterConfig = config
            maybeStartRouter()
        }
        return START_NOT_STICKY
    }

    override fun onBind(intent: Intent?): IBinder {
        NativeLog.i("AgentForegroundService.onBind")
        return binder
    }

    override fun onUnbind(intent: Intent?): Boolean {
        NativeLog.i("AgentForegroundService.onUnbind")
        pendingForegroundActive = false
        if (AragentJni.isLoaded) {
            runCatching { AragentJni.setForegroundActive(false) }
        }
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        NativeLog.i("AgentForegroundService.onDestroy runtimeStarted=$runtimeStarted")
        if (runtimeStarted) {
            workExecutor.execute { runCatching { AragentJni.shutdownRuntime() } }
            runtimeStarted = false
        }
        val client = routerClient
        workExecutor.execute { runCatching { runBlocking { client.stop() } } }
        routerClient.unbind()
        workExecutor.shutdown()
        if (foregroundStarted.getAndSet(false)) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        }
        super.onDestroy()
    }

    private fun maybeStartRouter() {
        val config = pendingRouterConfig ?: return
        if (!routerClient.isConnected) return
        pendingRouterConfig = null
        workExecutor.execute {
            val status = runBlocking { routerClient.start(config) }
            NativeLog.i("AgentForegroundService maybeStartRouter status=$status")
            updateNotification(if (isRouterReady(status)) "Router running" else "Router unavailable")
        }
    }

    private fun stopAgent() {
        NativeLog.i("AgentForegroundService.stopAgent runtimeStarted=$runtimeStarted")
        if (runtimeStarted) {
            workExecutor.execute { runCatching { AragentJni.shutdownRuntime() } }
            runtimeStarted = false
        }
        workExecutor.execute { runCatching { runBlocking { routerClient.stop() } } }
        if (foregroundStarted.getAndSet(false)) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        }
        stopSelf()
    }

    private fun startForegroundCompat(notification: Notification) {
        if (!foregroundStarted.compareAndSet(false, true)) {
            updateNotification("Agent ready")
            return
        }
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE,
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
    }

    private fun updateNotification(text: String) {
        val manager = getSystemService(NotificationManager::class.java)
        manager.notify(NOTIFICATION_ID, buildNotification(text))
    }

    private fun buildNotification(text: String): Notification {
        val launchIntent = packageManager.getLaunchIntentForPackage(packageName)
        val contentIntent = launchIntent?.let {
            PendingIntent.getActivity(
                this,
                0,
                it,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
        }
        val stopIntent = Intent(this, AgentForegroundService::class.java).setAction(ACTION_STOP)
        val stopAction = PendingIntent.getService(
            this,
            1,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_agent_notification)
            .setContentTitle("Aragent")
            .setContentText(text)
            .setContentIntent(contentIntent)
            .setOngoing(true)
            .setSilent(true)
            .addAction(0, "Stop", stopAction)
            .build()
    }

    private fun createNotificationChannel() {
        val channel = NotificationChannel(
            CHANNEL_ID,
            "Agent runtime",
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Keeps the coding agent and router running"
            setShowBadge(false)
        }
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
    }

    private fun isRuntimeRunning(result: String): Boolean {
        val ok = runCatching { JSONObject(result).optBoolean("ok") }.getOrDefault(false)
        if (ok) return true
        // A re-init after rotation/rebind is already running, not a failure.
        return result.contains("already initialized", ignoreCase = true)
    }

    private fun isRouterReady(status: String): Boolean =
        runCatching {
            JSONObject(status).optString("status") == "running"
        }.getOrDefault(false)

    companion object {
        const val ACTION_STOP = "dev.aragent.core.nativebridge.action.STOP"
        const val EXTRA_ROUTER_CONFIG = "dev.aragent.core.nativebridge.extra.ROUTER_CONFIG"
        private const val CHANNEL_ID = "agent_runtime"
        private const val NOTIFICATION_ID = 1
        private const val NOT_READY = """{"ok":false,"error":"agent runtime not ready"}"""
    }
}
