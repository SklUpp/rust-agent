package dev.aragent.agent

/** JNI binding for `libaragent_android.so` (`crates/aragent-android`). */
internal object AgentNative {
    private const val LIBRARY = "aragent_android"

    @Volatile
    private var loaded = false

    @Synchronized
    private fun ensureLoaded() {
        if (loaded) return
        System.loadLibrary(LIBRARY)
        loaded = true
    }

    fun initRuntime(
        sessionsDir: String,
        workspaceDir: String,
        routerUrl: String,
        apiKey: String,
        totalMemMb: Long,
    ): String {
        ensureLoaded()
        return nativeInitRuntime(sessionsDir, workspaceDir, routerUrl, apiKey, totalMemMb)
    }

    fun request(raw: String): String {
        ensureLoaded()
        return nativeRequest(raw)
    }

    fun drainEvents(): String {
        ensureLoaded()
        return nativeDrainEvents()
    }

    fun setForeground(active: Boolean) {
        ensureLoaded()
        nativeSetForeground(active)
    }

    fun setVerbose(on: Boolean) {
        if (!loaded) return
        nativeSetVerbose(on)
    }

    fun shutdown() {
        if (!loaded) return
        nativeShutdown()
    }

    private external fun nativeInitRuntime(
        sessionsDir: String,
        workspaceDir: String,
        routerUrl: String,
        apiKey: String,
        totalMemMb: Long,
    ): String

    private external fun nativeRequest(raw: String): String

    private external fun nativeDrainEvents(): String

    private external fun nativeSetForeground(active: Boolean)

    private external fun nativeSetVerbose(on: Boolean)

    private external fun nativeShutdown()
}
