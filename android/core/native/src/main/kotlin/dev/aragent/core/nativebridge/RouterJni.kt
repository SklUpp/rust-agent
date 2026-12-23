package dev.aragent.core.nativebridge

/**
 * JNI binding for `librouter.so` (Go c-shared, `router-android/`).
 *
 * The native methods return JSON strings; errors are encoded in the JSON, so
 * calls never throw. `startRouter` and `stopRouter` may block and must not run
 * on the main thread. The VM owns returned strings; nothing is freed here.
 */
object RouterJni {
    private const val LIBRARY = "router"

    @Volatile
    private var loaded = false

    @Synchronized
    fun load() {
        if (loaded) return
        NativeLog.i("RouterJni.load: loading librouter.so")
        System.loadLibrary(LIBRARY)
        loaded = true
        NativeLog.i("RouterJni.load: librouter.so loaded")
    }

    @Synchronized
    fun start(configJson: String): String {
        load()
        NativeLog.i("RouterJni.start: invoking nativeStartRouter")
        val result = nativeStartRouter(configJson)
        NativeLog.i("RouterJni.start: result=$result")
        return result
    }

    @Synchronized
    fun stop(): Int {
        load()
        val rc = nativeStopRouter()
        NativeLog.i("RouterJni.stop: rc=$rc")
        return rc
    }

    @Synchronized
    fun status(): String {
        load()
        return nativeRouterStatus()
    }

    external fun nativeStartRouter(configJson: String): String

    external fun nativeStopRouter(): Int

    external fun nativeRouterStatus(): String
}
