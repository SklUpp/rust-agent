package dev.aragent.core.nativebridge

import android.app.Service
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.Message
import android.os.Messenger
import android.os.RemoteException

/**
 * Hosts `librouter.so` in the dedicated `:router` process. Cross-process calls
 * use [Messenger], because a concrete Binder object is not visible across
 * processes.
 */
class RouterService : Service() {

    private lateinit var handlerThread: HandlerThread
    private lateinit var handler: Handler
    private lateinit var messenger: Messenger

    @Volatile
    private var loadError: String? = null

    override fun onCreate() {
        super.onCreate()
        handlerThread = HandlerThread("router-jni").apply { start() }
        handler = Handler(handlerThread.looper) { message ->
            when (message.what) {
                RouterIpc.MSG_START_ROUTER -> {
                    val config = message.data?.getString(RouterIpc.KEY_CONFIG).orEmpty()
                    replyString(message, startRouter(config))
                }
                RouterIpc.MSG_STOP_ROUTER -> replyStop(message)
                RouterIpc.MSG_ROUTER_STATUS -> replyString(message, routerStatus())
            }
            true
        }
        messenger = Messenger(handler)
        loadError = try {
            RouterJni.load()
            null
        } catch (_: Throwable) {
            RouterIpc.ERROR_LIBRARY
        }
    }

    override fun onBind(intent: Intent?): IBinder = messenger.binder

    override fun onDestroy() {
        handler.post { runCatching { RouterJni.stop() } }
        handlerThread.quitSafely()
        super.onDestroy()
    }

    private fun startRouter(configJson: String): String {
        loadError?.let { return it }
        if (configJson.isBlank()) {
            return """{"status":"error","error":"router config is empty"}"""
        }
        return runCatching { RouterJni.start(configJson) }
            .getOrElse { """{"status":"error","error":"router start failed"}""" }
    }

    private fun routerStatus(): String {
        loadError?.let { return it }
        return runCatching { RouterJni.status() }
            .getOrElse { RouterIpc.ERROR_LIBRARY }
    }

    private fun stopRouter(): Int {
        loadError?.let { return -1 }
        return runCatching { RouterJni.stop() }.getOrDefault(-1)
    }

    private fun replyString(message: Message, result: String) {
        val replyTo = message.replyTo ?: return
        val reply = Message.obtain(null, message.what).apply {
            arg1 = message.arg1
            data = Bundle().apply { putString(RouterIpc.KEY_RESULT, result) }
        }
        send(replyTo, reply)
    }

    private fun replyStop(message: Message) {
        val replyTo = message.replyTo ?: return
        val code = stopRouter()
        val reply = Message.obtain(null, message.what).apply {
            arg1 = message.arg1
            data = Bundle().apply {
                putInt(RouterIpc.KEY_RESULT_INT, code)
                putString(RouterIpc.KEY_RESULT, routerStatus())
            }
        }
        send(replyTo, reply)
    }

    private fun send(replyTo: Messenger, reply: Message) {
        try {
            replyTo.send(reply)
        } catch (_: RemoteException) {
            // Client went away; nothing to recover.
        }
    }
}
