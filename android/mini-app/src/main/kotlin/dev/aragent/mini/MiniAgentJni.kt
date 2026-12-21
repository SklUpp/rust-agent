package dev.aragent.mini

/** JNI binding for `libminiagent.so` (`crates/mini-agent-jni`). */
internal object MiniAgentJni {
    private const val LIBRARY = "miniagent"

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
    ): String {
        ensureLoaded()
        return nativeInitRuntime(sessionsDir, workspaceDir, routerUrl, apiKey)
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

    fun shutdown() {
        if (!loaded) return
        nativeShutdown()
    }

    private external fun nativeInitRuntime(
        sessionsDir: String,
        workspaceDir: String,
        routerUrl: String,
        apiKey: String,
    ): String

    private external fun nativeRequest(raw: String): String

    private external fun nativeDrainEvents(): String

    private external fun nativeSetForeground(active: Boolean)

    private external fun nativeShutdown()
}
