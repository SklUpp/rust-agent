package dev.aragent.agent

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.graphics.drawable.Icon
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

/** Notification Stop action sent by the foreground-notification
 *  PendingIntent to this service. */
internal const val AGENT_SERVICE_ACTION_STOP = "dev.aragent.agent.action.STOP_AGENT"

/** Pure `onStartCommand` routing: the notification Stop action
 *  shuts the runtime down; a null intent (system restart we cannot
 *  honor) only stops the service; any other start shows the
 *  foreground notification. Extracted so the stop routing is
 *  unit-testable without a Service harness. */
internal enum class AgentServiceStartDecision {
    StopAgent,
    StopSelfOnly,
    StartForeground,
}

internal fun agentServiceStartDecision(action: String?, hasIntent: Boolean): AgentServiceStartDecision =
    when {
        !hasIntent -> AgentServiceStartDecision.StopSelfOnly
        action == AGENT_SERVICE_ACTION_STOP -> AgentServiceStartDecision.StopAgent
        else -> AgentServiceStartDecision.StartForeground
    }

/** Hosts `libaragent_android.so` in the dedicated `:server` process. */
class AgentService : Service() {

    private val runtimeLock = Any()

    @Volatile
    private var runtimeInitialized = false

    private val binder = object : IAgentService.Stub() {
        override fun initRuntime(
            sessionsDir: String,
            workspaceDir: String,
            routerUrl: String,
            apiKey: String,
        ): String = synchronized(runtimeLock) {
            if (runtimeInitialized) {
                """{"ok":true}"""
            } else {
                runCatching { AgentNative.shutdown() }
                    .onFailure { Log.e(TAG, "pre-init shutdown failed", it) }
                runCatching { PythonProvisioning.provision(this@AgentService.applicationContext) }
                    .onFailure { Log.e(TAG, "bundled Python provisioning failed", it) }
                runCatching { GitProvisioning.provision(this@AgentService.applicationContext) }
                    .onFailure { Log.e(TAG, "bundled git provisioning failed", it) }
                val result = runCatching {
                    val totalMemMb = runCatching { deviceTotalMemMb(applicationContext) }.getOrDefault(0L)
                    AgentNative.initRuntime(sessionsDir, workspaceDir, routerUrl, apiKey, totalMemMb)
                }.getOrElse {
                    Log.e(TAG, "initRuntime failed", it)
                    """{"ok":false,"error":"native runtime initialization failed"}"""
                }
                runtimeInitialized = isInitSuccess(result)
                result
            }
        }

        override fun request(raw: String): String = runCatching {
            AgentNative.request(raw)
        }.getOrElse {
            Log.e(TAG, "request failed", it)
            """{"v":1,"id":"","ok":false,"error":{"code":"Internal","message":"native request failed"}}"""
        }

        override fun drainEvents(): String = runCatching {
            AgentNative.drainEvents()
        }.getOrElse {
            Log.e(TAG, "drainEvents failed", it)
            """{"events":[],"hasMore":false}"""
        }

        override fun setForeground(active: Boolean) {
            runCatching { AgentNative.setForeground(active) }
                .onFailure { Log.e(TAG, "setForeground failed", it) }
        }

        override fun shutdown() {
            synchronized(runtimeLock) {
                runtimeInitialized = false
                runCatching { AgentNative.shutdown() }
                    .onFailure { Log.e(TAG, "shutdown failed", it) }
            }
            stopSelf()
        }
    }

    override fun onCreate() {
        super.onCreate()
        createChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (agentServiceStartDecision(intent?.action, intent != null)) {
            AgentServiceStartDecision.StopAgent -> {
                stopAgent()
                return START_NOT_STICKY
            }
            AgentServiceStartDecision.StopSelfOnly -> {
                stopSelf()
                return START_NOT_STICKY
            }
            AgentServiceStartDecision.StartForeground -> Unit
        }
        val stopPendingIntent = PendingIntent.getService(
            this,
            1,
            Intent(this, AgentService::class.java).setAction(AGENT_SERVICE_ACTION_STOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val notification = Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_dialog_info)
            .setContentTitle(getString(R.string.app_title))
            .setContentText(getString(R.string.agent_runtime_running))
            .setContentIntent(
                PendingIntent.getActivity(
                    this,
                    0,
                    Intent(this, MainActivity::class.java),
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                ),
            )
            .addAction(
                Notification.Action.Builder(
                    Icon.createWithResource(this, android.R.drawable.ic_menu_close_clear_cancel),
                    getString(R.string.agent_runtime_stop),
                    stopPendingIntent,
                ).build(),
            )
            .build()
        startForegroundCompat(notification)
        return START_NOT_STICKY
    }

    /** Notification Stop: the service is bound (BIND_AUTO_CREATE), so
     *  stopSelf() alone would never reach onDestroy while bound —
     *  shut the native runtime down explicitly (mirrors the binder
     *  shutdown and the legacy stopAgent), drop the foreground
     *  notification, then exit this dedicated process so the binding
     *  drops and the UI process unbinds (see stopAgent). */
    private fun stopAgent() {
        synchronized(runtimeLock) {
            if (runtimeInitialized) {
                runtimeInitialized = false
                runCatching { AgentNative.shutdown() }
                    .onFailure { Log.e(TAG, "shutdown on stop failed", it) }
            }
        }
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
        // A bound service only reaches onDestroy after the client
        // unbinds, and the client would otherwise stay bound to this
        // shut-down runtime forever (the UI hangs on a dead engine).
        // This process hosts only this service and the native runtime
        // was shut down cleanly above, so exit it: the binding drops,
        // the UI process observes the disconnect, unbinds, and
        // surfaces Stopped/Disconnected instead of a live connection
        // to nothing.
        android.os.Process.killProcess(android.os.Process.myPid())
    }

    private fun startForegroundCompat(notification: Notification) {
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

    override fun onBind(intent: Intent?): IBinder = binder

    override fun onDestroy() {
        synchronized(runtimeLock) {
            runtimeInitialized = false
            runCatching { AgentNative.shutdown() }
                .onFailure { Log.e(TAG, "shutdown on destroy failed", it) }
        }
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }

    private fun isInitSuccess(result: String): Boolean = runCatching {
        Json.parseToJsonElement(result).jsonObject["ok"]?.jsonPrimitive?.booleanOrNull == true
    }.getOrDefault(false)

    private fun createChannel() {
        val manager = getSystemService(NotificationManager::class.java)
        val channel = NotificationChannel(
            CHANNEL_ID,
            getString(R.string.agent_runtime_channel_name),
            NotificationManager.IMPORTANCE_LOW,
        )
        manager.createNotificationChannel(channel)
    }

    private companion object {
        const val TAG = "AgentSvc"
        const val CHANNEL_ID = "agent_runtime"
        const val NOTIFICATION_ID = 1
    }
}
