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
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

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

    /**
     * Stop seam for tests: production delegates to [RouterJni.stop].
     * Wave 0 G3 keeps the invocation itself on the handler thread.
     */
    internal var routerStopper: () -> Int = { RouterJni.stop() }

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
                    replyString(message, startRouter(config))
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
        // Wave 0 A18 + G3: stop the Go router BEFORE quitting the handler
        // thread (posting then quitting races the stop away and can orphan
        // the Go process), but run the stop itself on the handler thread
        // with a short latch — RouterJni.stop() must not block Main and
        // may otherwise wait out its full native timeout.
        stopRouterBounded()
        if (::handlerThread.isInitialized) {
            handlerThread.quitSafely()
        }
        super.onDestroy()
    }

    private fun stopRouterBounded() {
        if (!::handlerThread.isInitialized) {
            runCatching { routerStopper() }
            return
        }
        val latch = CountDownLatch(1)
        val posted = handler.post {
            runCatching { routerStopper() }
            latch.countDown()
        }
        if (!posted) {
            NativeLog.w("RouterService stop post rejected; stopping inline")
            runCatching { routerStopper() }
            return
        }
        val stopped = try {
            latch.await(STOP_LATCH_TIMEOUT_MS, TimeUnit.MILLISECONDS)
        } catch (e: InterruptedException) {
            Thread.currentThread().interrupt()
            false
        }
        if (!stopped) {
            NativeLog.w(
                "RouterService stop exceeded ${STOP_LATCH_TIMEOUT_MS}ms; " +
                    "continuing teardown (process exit takes the Go side)",
            )
        }
    }

    private fun startRouter(configJson: String): String {
        loadError?.let {
            NativeLog.e("RouterService startRouter skipped: $it")
            return it
        }
        if (configJson.isBlank()) {
            NativeLog.w("RouterService startRouter rejected empty config")
            return """{"status":"error","error":"router config is empty"}"""
        }
        // The OpenCode Go key travels inside the envelope and Go applies it
        // with os.Setenv. Kotlin Os.setenv would only reach C environ, which
        // Go's os.Getenv never re-reads after process start.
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

    private companion object {
        /** Owner gate (Wave 0 G3): latch budget inside the 1.0–1.5 s band. */
        const val STOP_LATCH_TIMEOUT_MS = 1_250L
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
