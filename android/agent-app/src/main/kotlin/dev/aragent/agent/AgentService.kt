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
import dev.aragent.core.diagnostics.DiagLog
import java.io.File
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

/** Notification Stop action sent by the foreground-notification
 *  PendingIntent to this service. */
internal const val AGENT_SERVICE_ACTION_STOP = "dev.aragent.agent.action.STOP_AGENT"

/** Staged attachments untouched for 7 days are treated as orphaned
 *  (crash leftovers) and pruned at `:server` startup. */
internal const val STAGED_ATTACHMENTS_MAX_AGE_MS = 7L * 24 * 60 * 60 * 1000

/** Deletes files in [dir] whose mtime is older than
 *  `nowMs - maxAgeMs`; returns the deleted count. Missing dir is a
 *  no-op. Pure over the filesystem for unit tests. */
internal fun pruneStaleStagedFiles(dir: File, nowMs: Long, maxAgeMs: Long): Int {
    val cutoff = nowMs - maxAgeMs
    var deleted = 0
    dir.listFiles().orEmpty().forEach { file ->
        val modified = file.lastModified()
        val stale = file.isFile && modified > 0L && modified < cutoff
        if (stale && file.delete()) {
            deleted++
        }
    }
    return deleted
}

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
                    .onFailure { logFailure("pre_init_shutdown_failed", "pre-init shutdown failed", it) }
                runCatching { PythonProvisioning.provision(this@AgentService.applicationContext) }
                    .onFailure { logFailure("python_provisioning_failed", "bundled Python provisioning failed", it) }
                runCatching { GitProvisioning.provision(this@AgentService.applicationContext) }
                    .onFailure { logFailure("git_provisioning_failed", "bundled git provisioning failed", it) }
                val result = runCatching {
                    AgentNative.initRuntime(sessionsDir, workspaceDir, routerUrl, apiKey)
                }.getOrElse {
                    logFailure("init_runtime_failed", "initRuntime failed", it)
                    """{"ok":false,"error":"native runtime initialization failed"}"""
                }
                runtimeInitialized = isInitSuccess(result)
                // Adopt the cross-process verbose window for
                // the Rust subscriber in this (:server) process.
                if (runtimeInitialized) {
                    runCatching {
                        AgentNative.setVerbose(DiagLog.verboseUntil() > System.currentTimeMillis())
                    }.onFailure { logFailure("set_verbose_failed", "native setVerbose failed", it) }
                }
                result
            }
        }

        override fun request(raw: String): String = runCatching {
            AgentNative.request(raw)
        }.getOrElse {
            logFailure("request_failed", "request failed", it)
            """{"v":1,"id":"","ok":false,"error":{"code":"Internal","message":"native request failed"}}"""
        }

        override fun drainEvents(): String = runCatching {
            AgentNative.drainEvents()
        }.getOrElse {
            logFailure("drain_events_failed", "drainEvents failed", it)
            // Surface transport loss; empty envelope hides it.
            """{"events":[],"hasMore":false,"transportLost":true}"""
        }

        override fun setForeground(active: Boolean) {
            runCatching { AgentNative.setForeground(active) }
                .onFailure { logFailure("set_foreground_failed", "setForeground failed", it) }
        }

        override fun setVerboseUntil(untilEpochMs: Long) {
            DiagLog.setVerboseUntil(untilEpochMs)
            runCatching {
                AgentNative.setVerbose(untilEpochMs > System.currentTimeMillis())
            }.onFailure { logFailure("set_verbose_failed", "native setVerbose failed", it) }
        }

        override fun shutdown() {
            synchronized(runtimeLock) {
                runtimeInitialized = false
                runCatching { AgentNative.shutdown() }
                    .onFailure { logFailure("shutdown_failed", "shutdown failed", it) }
            }
            stopSelf()
        }
    }

    override fun onCreate() {
        super.onCreate()
        createChannel()
        pruneStaleStagedAttachmentsAsync()
    }

    /** Startup GC of orphaned staged attachments (staged by the UI
     *  process but never sent/removed, e.g. after a crash): deletes
     *  files in `agent/staging` older than [STAGED_ATTACHMENTS_MAX_AGE_MS]
     *  on a daemon thread. Live drafts are far younger than the bound. */
    private fun pruneStaleStagedAttachmentsAsync() {
        val dir = File(filesDir, "agent/staging")
        Thread(
            {
                runCatching {
                    pruneStaleStagedFiles(dir, System.currentTimeMillis(), STAGED_ATTACHMENTS_MAX_AGE_MS)
                }
            },
            "staging-gc",
        ).apply {
            isDaemon = true
            start()
        }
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
                    .onFailure { logFailure("shutdown_on_stop_failed", "shutdown on stop failed", it) }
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
        // Drain the flight recorder to disk first: killProcess would
        // otherwise discard every unflushed diagnostic line.
        runCatching { runBlocking { DiagLog.flush() } }
            .onFailure { logFailure("flush_on_stop_failed", "DiagLog.flush on stop failed", it) }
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
                .onFailure { logFailure("shutdown_on_destroy_failed", "shutdown on destroy failed", it) }
        }
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }

    private fun isInitSuccess(result: String): Boolean = runCatching {
        Json.parseToJsonElement(result).jsonObject["ok"]?.jsonPrimitive?.booleanOrNull == true
    }.onFailure {
        DiagLog.w(
            "service",
            "init_result_parse_failed",
            "initRuntime result parse failed",
            mapOf("err" to it.javaClass.simpleName, "msg" to it.message.orEmpty()),
            it,
        )
    }.getOrDefault(false)

    private fun logFailure(event: String, message: String, error: Throwable) {
        DiagLog.e(
            "service",
            event,
            message,
            mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
            error,
        )
    }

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
        const val CHANNEL_ID = "agent_runtime"
        const val NOTIFICATION_ID = 1
    }
}
