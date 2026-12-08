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
        System.loadLibrary(LIBRARY)
        loaded = true
    }

    @Synchronized
    fun start(configJson: String): String {
        load()
        return nativeStartRouter(configJson)
    }

    @Synchronized
    fun stop(): Int {
        load()
        return nativeStopRouter()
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
