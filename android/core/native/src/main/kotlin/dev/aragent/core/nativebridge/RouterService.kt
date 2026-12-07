package dev.aragent.core.nativebridge

import android.app.Service
import android.content.Intent
import android.os.Binder
import android.os.IBinder

/**
 * Owns `librouter.so` in the dedicated `:router` process. Started and bound by
 * [AgentForegroundService] with `BIND_IMPORTANT`; never exported.
 */
class RouterService : Service() {
    inner class RouterBinder : Binder() {
        fun startRouter(configJson: String): String = RouterJni.start(configJson)

        fun stopRouter(): Int = RouterJni.stop()

        fun routerStatus(): String = RouterJni.status()
    }

    private val binder = RouterBinder()

    override fun onCreate() {
        super.onCreate()
        RouterJni.load()
    }

    override fun onBind(intent: Intent?): IBinder = binder

    override fun onDestroy() {
        runCatching { RouterJni.stop() }
        super.onDestroy()
    }
}
