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
import dev.aragent.core.diagnostics.DiagLog
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.withTimeoutOrNull
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/**
 * Suspending client for [RouterService]'s Messenger IPC. Each call
 * suspends the caller until the `:router` process replies (or times
 * out) — no thread ever blocks on a reply, so calls are safe from
 * any dispatcher. Replies are dispatched on a dedicated
 * [HandlerThread], so no `Looper` of the caller's thread is involved.
 *
 * [unbind] is terminal: it sets the one-way `closed` fence, completes or fails
 * every pending bind/request wait, and quits the reply thread with
 * [HandlerThread.quitSafely]. A closed client never binds again; create a new
 * instance to reconnect.
 */
class RouterClient(private val context: Context) {

    private val pending = ConcurrentHashMap<Int, CompletableDeferred<Bundle>>()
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
        pending.remove(message.arg1)?.complete(message.data ?: Bundle())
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
        // Null first: a callback racing unbind must not post to a
        // dying messenger (agent-binder precedent).
        val conn = connection
        connection = null
        messenger = null
        if (conn != null) runCatching { context.unbindService(conn) }
        bindWaiter?.complete(false)
        failPending()
        replyThread.quitSafely()
    }

    suspend fun start(configJson: String): String =
        request(RouterIpc.MSG_START_ROUTER, configJson, START_TIMEOUT_MS)
            ?.getString(RouterIpc.KEY_RESULT)
            ?: RouterIpc.ERROR_DISCONNECTED

    suspend fun stop(): Int =
        request(RouterIpc.MSG_STOP_ROUTER, null, STOP_TIMEOUT_MS)
            ?.getInt(RouterIpc.KEY_RESULT_INT, -1)
            ?: -1

    suspend fun status(): String =
        request(RouterIpc.MSG_ROUTER_STATUS, null, STATUS_TIMEOUT_MS)
            ?.getString(RouterIpc.KEY_RESULT)
            ?: RouterIpc.ERROR_DISCONNECTED

    private suspend fun request(what: Int, configJson: String?, timeoutMs: Long): Bundle? {
        if (closed) return null
        var service = messenger
        if (service == null) {
            bind()
            if (closed) return null
            if (!awaitBind()) {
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
        val deferred = CompletableDeferred<Bundle>()
        pending[id] = deferred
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
        return try {
            withTimeoutOrNull(timeoutMs) { deferred.await() }
        } catch (error: CancellationException) {
            pending.remove(id)
            throw error
        } ?: run {
            NativeLog.w("RouterClient request what=$what id=$id timed out (${timeoutMs}ms)")
            pending.remove(id)
            Bundle().apply {
                putString(RouterIpc.KEY_RESULT, RouterIpc.ERROR_TIMEOUT)
                putInt(RouterIpc.KEY_RESULT_INT, -1)
            }
        }
    }

    /** Waits up to [REBIND_WAIT_MS] for the in-flight bind; `false` on
     *  timeout or failure. Caller cancellation propagates as
     *  [CancellationException] from the underlying await. */
    private suspend fun awaitBind(): Boolean {
        val waiter = bindWaiter ?: run {
            DiagLog.w("router-client", "await_bind_missing", "awaitBind called without waiter")
            return false
        }
        return withTimeoutOrNull(REBIND_WAIT_MS) { waiter.await() } ?: run {
            DiagLog.w(
                "router-client",
                "await_bind_timeout",
                "awaitBind timed out after ${REBIND_WAIT_MS}ms",
                mapOf("timeoutMs" to REBIND_WAIT_MS),
            )
            false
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
            entry.value.complete(error)
        }
    }

    private companion object {
        const val START_TIMEOUT_MS = 90_000L
        const val STOP_TIMEOUT_MS = 30_000L
        const val STATUS_TIMEOUT_MS = 10_000L
        const val REBIND_WAIT_MS = 2_000L
    }
}
