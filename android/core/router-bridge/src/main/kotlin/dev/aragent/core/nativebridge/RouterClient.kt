package dev.aragent.core.nativebridge

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.Message
import android.os.Messenger
import android.os.RemoteException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/**
 * Synchronous client for [RouterService]'s Messenger IPC. Each call blocks the
 * caller until the `:router` process replies (or times out); call only from a
 * worker thread — never the main thread. Replies are dispatched on a dedicated
 * [HandlerThread], so no `Looper` of the caller's thread is involved.
 *
 * [unbind] is terminal: it sets the one-way `closed` fence, completes or fails
 * every pending bind/request wait, and quits the reply thread with
 * [HandlerThread.quitSafely]. A closed client never binds again; create a new
 * instance to reconnect.
 */
class RouterClient(private val context: Context) {

    private class Pending {
        val result = CompletableDeferred<Bundle>()
    }

    private val pending = ConcurrentHashMap<Int, Pending>()
    private val nextId = AtomicInteger(1)

    @Volatile
    private var messenger: Messenger? = null

    /** One-way detach flag: after [unbind] this client never binds again. */
    @Volatile
    private var closed = false

    /** Completed `true` on connect, `false` on disconnect/bind failure/[unbind]. */
    @Volatile
    private var bindWaiter: CompletableDeferred<Boolean>? = null

    private var connection: ServiceConnection? = null

    var onConnected: (() -> Unit)? = null

    val isConnected: Boolean get() = messenger != null

    private val replyThread = HandlerThread("router-client-reply").apply { start() }
    private val replyHandler = Handler(replyThread.looper) { message ->
        pending.remove(message.arg1)?.result?.complete(message.data ?: Bundle())
        true
    }
    private val replyMessenger = Messenger(replyHandler)

    @Synchronized
    fun bind() {
        if (closed) return
        if (connection != null) return
        NativeLog.i("RouterClient.bind")
        val waiter = CompletableDeferred<Boolean>()
        bindWaiter = waiter
        val serviceConnection = object : ServiceConnection {
            override fun onServiceConnected(name: ComponentName, service: IBinder) {
                if (closed) return
                NativeLog.i("RouterClient.onServiceConnected")
                messenger = Messenger(service)
                waiter.complete(true)
                onConnected?.invoke()
            }

            override fun onServiceDisconnected(name: ComponentName) {
                if (closed) return
                NativeLog.w("RouterClient.onServiceDisconnected")
                connection = null
                messenger = null
                waiter.complete(false)
                failPending()
            }

            override fun onBindingDied(name: ComponentName) {
                if (closed) return
                NativeLog.w("RouterClient.onBindingDied")
                connection = null
                messenger = null
                waiter.complete(false)
                failPending()
            }
        }
        connection = serviceConnection
        val bound = context.bindService(
            Intent(context, RouterService::class.java),
            serviceConnection,
            Context.BIND_AUTO_CREATE or Context.BIND_IMPORTANT,
        )
        if (!bound) {
            NativeLog.e("RouterClient.bind failed (bindService returned false)")
            connection = null
            waiter.complete(false)
            failPending()
        }
    }

    @Synchronized
    fun unbind() {
        closed = true
        NativeLog.i("RouterClient.unbind")
        connection?.let { runCatching { context.unbindService(it) } }
        connection = null
        messenger = null
        bindWaiter?.complete(false)
        failPending()
        replyThread.quitSafely()
    }

    fun start(configJson: String): String =
        request(RouterIpc.MSG_START_ROUTER, configJson, START_TIMEOUT_MS)
            ?.getString(RouterIpc.KEY_RESULT)
            ?: RouterIpc.ERROR_DISCONNECTED

    fun stop(): Int =
        request(RouterIpc.MSG_STOP_ROUTER, null, STOP_TIMEOUT_MS)
            ?.getInt(RouterIpc.KEY_RESULT_INT, -1)
            ?: -1

    fun status(): String =
        request(RouterIpc.MSG_ROUTER_STATUS, null, STATUS_TIMEOUT_MS)
            ?.getString(RouterIpc.KEY_RESULT)
            ?: RouterIpc.ERROR_DISCONNECTED

    private fun request(what: Int, configJson: String?, timeoutMs: Long): Bundle? {
        if (closed) return null
        var service = messenger
        if (service == null) {
            bind()
            if (closed) return null
            val waiter = bindWaiter
            val connected: Boolean =
                if (waiter == null) {
                    false
                } else {
                    try {
                        runBlocking {
                            withTimeoutOrNull(REBIND_WAIT_MS) { waiter.await() }
                        } ?: false
                    } catch (_: InterruptedException) {
                        Thread.currentThread().interrupt()
                        false
                    }
                }
            if (!connected) {
                if (closed) return null
                NativeLog.w("RouterClient request what=$what skipped: not connected")
                return null
            }
            if (closed) return null
            service = messenger ?: run {
                NativeLog.w("RouterClient request what=$what skipped: not connected")
                return null
            }
        }
        if (closed) return null
        val id = nextId.getAndIncrement()
        val request = Pending()
        pending[id] = request
        if (closed) {
            pending.remove(id)
            return null
        }
        val message = Message.obtain(null, what).apply {
            arg1 = id
            replyTo = replyMessenger
            data = Bundle().apply {
                configJson?.let { putString(RouterIpc.KEY_CONFIG, it) }
            }
        }
        try {
            service.send(message)
        } catch (e: RemoteException) {
            NativeLog.e("RouterClient request what=$what id=$id RemoteException", e)
            pending.remove(id)
            return null
        }
        return runBlocking {
            withTimeoutOrNull(timeoutMs) { request.result.await() }
        } ?: run {
            NativeLog.w("RouterClient request what=$what id=$id timed out (${timeoutMs}ms)")
            pending.remove(id)
            Bundle().apply {
                putString(RouterIpc.KEY_RESULT, RouterIpc.ERROR_TIMEOUT)
                putInt(RouterIpc.KEY_RESULT_INT, -1)
            }
        }
    }

    private fun failPending() {
        val error = Bundle().apply {
            putString(RouterIpc.KEY_RESULT, RouterIpc.ERROR_DISCONNECTED)
            putInt(RouterIpc.KEY_RESULT_INT, -1)
        }
        val iterator = pending.entries.iterator()
        while (iterator.hasNext()) {
            val entry = iterator.next()
            iterator.remove()
            entry.value.result.complete(error)
        }
    }

    private companion object {
        const val START_TIMEOUT_MS = 90_000L
        const val STOP_TIMEOUT_MS = 30_000L
        const val STATUS_TIMEOUT_MS = 10_000L
        const val REBIND_WAIT_MS = 2_000L
    }
}
