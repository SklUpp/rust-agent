package dev.aragent.core.nativebridge

import android.content.Context
import android.system.Os
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import java.io.File

/** Kotlin side of the `FrameSink` JNI callback in `libaragent.so`. */
fun interface FrameSink {
    fun onFrame(frameJson: String)
}

/**
 * Thin JNI binding for `libaragent.so` (`crates/aragent-jni`).
 *
 * [initialize] must run before any other member: it loads the library and sets
 * `HOME`, `PI_CONFIG_DIR` and `TMPDIR` for the native runtime. [frames] is a
 * non-blocking, drop-oldest stream of RPC JSON frames emitted by the runtime.
 */
object AragentJni {
    private val _frames = MutableSharedFlow<String>(
        replay = 0,
        extraBufferCapacity = 128,
        onBufferOverflow = BufferOverflow.DROP_OLDEST,
    )
    val frames: SharedFlow<String> = _frames.asSharedFlow()

    @Volatile
    var isLoaded: Boolean = false
        private set

    @Synchronized
    fun initialize(context: Context) {
        if (isLoaded) return
        NativeLog.i("AragentJni.initialize: loading libaragent.so")
        System.loadLibrary("aragent")
        val files = context.filesDir
        val homeDir = File(files, "home")
        val localBinDir = File(homeDir, ".local/bin")
        val binDir = File(files, "bin")
        val prefixDir = File(files, "usr")
        val usrBinDir = File(prefixDir, "bin")
        val tmpDir = File(context.cacheDir, "tmp")
        setenv("HOME", homeDir)
        setenv("PI_CONFIG_DIR", File(files, "aragent"))
        setenv("PREFIX", prefixDir)
        setenv("TMPDIR", tmpDir)
        setenv("TMP", tmpDir)
        setenv("TEMP", tmpDir)
        ensureExecutableDir(binDir)
        ensureExecutableDir(usrBinDir)
        ensureExecutableDir(localBinDir)
        setEnvIfAbsent("SHELL", "/system/bin/sh")
        setEnvIfAbsent("TERM", "xterm-256color")
        setEnvIfAbsent("LANG", "C.UTF-8")
        val pathEntries = buildList {
            context.applicationInfo.nativeLibraryDir?.takeIf { it.isNotBlank() }?.let(::add)
            add("/system/bin")
            add("/system/xbin")
            add(binDir.absolutePath)
            add(usrBinDir.absolutePath)
            add(localBinDir.absolutePath)
            Os.getenv("PATH")
                ?.split(':')
                ?.filter { it.isNotBlank() }
                ?.forEach(::add)
        }.distinct()
        val resolvedPath = pathEntries.joinToString(":")
        Os.setenv("PATH", resolvedPath, true)
        isLoaded = true
        NativeLog.i(
            "AragentJni.initialize: ready home=${homeDir.absolutePath} prefix=${prefixDir.absolutePath} path=$resolvedPath",
        )
    }

    /** Returns the native `{"ok":true}` / `{"ok":false,"error":"…"}` result JSON. */
    fun startRuntime(configJson: String): String {
        check(isLoaded) { "AragentJni.initialize() must be called before startRuntime()" }
        NativeLog.i("AragentJni.startRuntime: invoking native initRuntime")
        val result = initRuntime(configJson, FRAME_SINK)
        NativeLog.i("AragentJni.startRuntime: result=$result")
        return result
    }

    private fun setenv(name: String, dir: File) {
        dir.mkdirs()
        Os.setenv(name, dir.absolutePath, true)
    }
    private fun ensureExecutableDir(dir: File) {
        dir.mkdirs()
        runCatching { Os.chmod(dir.absolutePath, 493) }
    }

    private fun setEnvIfAbsent(name: String, value: String) {
        if (Os.getenv(name).isNullOrBlank()) {
            Os.setenv(name, value, false)
        }
    }

    private object FRAME_SINK : FrameSink {
        override fun onFrame(frameJson: String) {
            _frames.tryEmit(frameJson)
        }
    }

    external fun initRuntime(configJson: String, frameSink: FrameSink): String

    external fun sendCommand(commandJson: String): String

    external fun getState(): String

    external fun getMessages(): String

    external fun setForegroundActive(active: Boolean)

    external fun cancelTurn(): String

    external fun listSessions(sessionsDir: String): String

    external fun deleteSession(sessionsDir: String, sessionId: String): String

    external fun getSettingsCatalog(workspaceDir: String, configDir: String): String

    external fun setSetting(
        workspaceDir: String,
        configDir: String,
        path: String,
        valueJson: String,
    ): String

    external fun runBlobGc(sessionsDir: String, apply: Boolean): String

    external fun moveSession(sessionsDir: String, sessionId: String, targetCwd: String): String

    external fun exportSessionZip(sessionsDir: String, sessionId: String, outputPath: String): String

    external fun shutdownRuntime()
}
