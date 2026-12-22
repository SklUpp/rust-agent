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
import android.system.Os
import java.io.File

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
        NativeLog.init(File(filesDir, "logs/router-svc.log"))
        NativeLog.i("RouterService.onCreate pid=${android.os.Process.myPid()}")
        handlerThread = HandlerThread("router-jni").apply { start() }
        handler = Handler(handlerThread.looper) { message ->
            when (message.what) {
                RouterIpc.MSG_START_ROUTER -> {
                    val config = message.data?.getString(RouterIpc.KEY_CONFIG).orEmpty()
                    NativeLog.i("RouterService MSG_START_ROUTER bytes=${config.length}")
                    replyString(message, startRouter(config, message.data?.getString(RouterIpc.KEY_OPENCODE_KEY).orEmpty()))
                }
                RouterIpc.MSG_STOP_ROUTER -> {
                    NativeLog.i("RouterService MSG_STOP_ROUTER")
                    replyStop(message)
                }
                RouterIpc.MSG_ROUTER_STATUS -> {
                    NativeLog.d("RouterService MSG_ROUTER_STATUS")
                    replyString(message, routerStatus())
                }
            }
            true
        }
        messenger = Messenger(handler)
        loadError = try {
            RouterJni.load()
            null
        } catch (t: Throwable) {
            NativeLog.e("RouterService failed to load librouter.so", t)
            RouterIpc.ERROR_LIBRARY
        }
    }

    override fun onBind(intent: Intent?): IBinder {
        NativeLog.i("RouterService.onBind")
        return messenger.binder
    }

    override fun onDestroy() {
        NativeLog.i("RouterService.onDestroy")
        handler.post { runCatching { RouterJni.stop() } }
        handlerThread.quitSafely()
        super.onDestroy()
    }

    private fun startRouter(configJson: String, openCodeKey: String): String {
        loadError?.let {
            NativeLog.e("RouterService startRouter skipped: $it")
            return it
        }
        if (configJson.isBlank()) {
            NativeLog.w("RouterService startRouter rejected empty config")
            return """{"status":"error","error":"router config is empty"}"""
        }
        if (openCodeKey.isBlank()) {
            runCatching { Os.unsetenv("OPENCODE_GO_API_KEY") }
            NativeLog.i("RouterService startRouter opencode key absent")
        } else if (runCatching { Os.setenv("OPENCODE_GO_API_KEY", openCodeKey, true) }.isSuccess) {
            NativeLog.i("RouterService startRouter opencode key present")
        } else {
            runCatching { Os.unsetenv("OPENCODE_GO_API_KEY") }
            NativeLog.e("RouterService startRouter opencode key inject failed")
        }
        return runCatching { RouterJni.start(configJson) }
            .getOrElse {
                NativeLog.e("RouterService startRouter threw", it)
                """{"status":"error","error":"router start failed"}"""
            }
    }

    private fun routerStatus(): String {
        loadError?.let { return it }
        return runCatching { RouterJni.status() }
            .getOrElse {
                NativeLog.e("RouterService routerStatus threw", it)
                RouterIpc.ERROR_LIBRARY
            }
    }

    private fun stopRouter(): Int {
        loadError?.let { return -1 }
        return runCatching { RouterJni.stop() }
            .onFailure { NativeLog.e("RouterService stopRouter threw", it) }
            .getOrDefault(-1)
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
