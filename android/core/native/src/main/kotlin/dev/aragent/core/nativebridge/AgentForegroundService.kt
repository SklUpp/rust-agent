package dev.aragent.core.nativebridge

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.content.pm.ServiceInfo
import android.os.Binder
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import kotlinx.coroutines.flow.SharedFlow
import org.json.JSONObject
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Foreground owner of the agent runtime (`libaragent.so`) and of the bound
 * `:router` process. Runs as `specialUse` on API 34+ and falls back to a plain
 * foreground service on API 26-33.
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
            if (AragentJni.isLoaded) AragentJni.setForegroundActive(active)
        }

        fun cancelTurn(): String =
            if (AragentJni.isLoaded) AragentJni.cancelTurn() else NOT_READY

        /** Blocking: call from a background thread. Returns the native result JSON. */
        fun startRuntime(configJson: String): String = runCatching {
            AragentJni.initialize(this@AgentForegroundService)
            val result = AragentJni.startRuntime(configJson)
            runtimeStarted = runCatching { JSONObject(result).optBoolean("ok") }.getOrDefault(false)
            result
        }.getOrElse { NOT_READY }

        /** Blocking: call from a background thread. */
        fun startRouter(configJson: String): String =
            routerBinder?.startRouter(configJson)
                ?: """{"status":"error","error":"router service not bound"}"""

        fun routerStatus(): String =
            routerBinder?.routerStatus()
                ?: """{"status":"stopped","error":"router service not bound"}"""

        /** Blocking: call from a background thread. */
        fun stopRouter(): Int = routerBinder?.stopRouter() ?: 0
    }

    private val binder = AgentBinder()
    private val routerWorker: ExecutorService = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "agent-router").apply { isDaemon = true }
    }
    private val foregroundStarted = AtomicBoolean(false)
    private var routerBinder: RouterService.RouterBinder? = null
    private var routerBound = false
    private var pendingRouterConfig: String? = null

    @Volatile
    private var runtimeStarted = false

    private val routerConnection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName, service: IBinder) {
            routerBinder = service as? RouterService.RouterBinder ?: return
            maybeStartRouter()
        }

        override fun onServiceDisconnected(name: ComponentName) {
            routerBinder = null
        }
    }

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
        bindRouter()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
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

    override fun onBind(intent: Intent?): IBinder = binder

    override fun onDestroy() {
        if (runtimeStarted) {
            runCatching { AragentJni.shutdownRuntime() }
            runtimeStarted = false
        }
        val binder = routerBinder
        routerWorker.execute { runCatching { binder?.stopRouter() } }
        routerWorker.shutdown()
        if (routerBound) {
            runCatching { unbindService(routerConnection) }
            routerBound = false
        }
        super.onDestroy()
    }

    private fun bindRouter() {
        routerBound = bindService(
            Intent(this, RouterService::class.java),
            routerConnection,
            Context.BIND_AUTO_CREATE or Context.BIND_IMPORTANT,
        )
    }

    private fun maybeStartRouter() {
        val config = pendingRouterConfig ?: return
        val binder = routerBinder ?: return
        pendingRouterConfig = null
        routerWorker.execute {
            val status = runCatching { binder.startRouter(config) }
                .getOrNull()
                ?: """{"status":"error","error":"router service not bound"}"""
            updateNotification(if (status.contains("\"running\"")) "Router running" else "Router unavailable")
        }
    }

    private fun stopAgent() {
        if (runtimeStarted) {
            runCatching { AragentJni.shutdownRuntime() }
            runtimeStarted = false
        }
        val binder = routerBinder
        routerWorker.execute { runCatching { binder?.stopRouter() } }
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

    companion object {
        const val ACTION_STOP = "dev.aragent.core.nativebridge.action.STOP"
        const val EXTRA_ROUTER_CONFIG = "dev.aragent.core.nativebridge.extra.ROUTER_CONFIG"
        private const val CHANNEL_ID = "agent_runtime"
        private const val NOTIFICATION_ID = 1
        private const val NOT_READY = """{"ok":false,"error":"agent runtime not ready"}"""
    }
}
