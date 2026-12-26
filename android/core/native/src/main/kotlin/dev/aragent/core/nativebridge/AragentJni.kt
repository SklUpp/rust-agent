package dev.aragent.core.nativebridge

import android.content.Context
import android.system.Os
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import java.io.BufferedInputStream
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.nio.file.Files
import java.util.zip.ZipInputStream

/** Kotlin side of the `FrameSink` JNI callback in `libaragent.so`. */
fun interface FrameSink {
    fun onFrame(frameJson: String)
}

/**
 * Thin JNI binding for `libaragent.so` (`crates/aragent-jni`).
 *
 * [initialize] must run before any other member: it loads the library, stages
 * the bundled Python stdlib, exposes the bundled interpreters, and sets
 * `HOME`, `PI_CONFIG_DIR`, `TMPDIR`, `PYTHONHOME`, `PYTHONPATH` and
 * `LD_LIBRARY_PATH` for the native runtime. [frames] is a non-blocking,
 * drop-oldest stream of RPC JSON frames emitted by the runtime.
 */
object AragentJni {
    private const val PYTHON_BUNDLE_ASSET = "python314.zip"
    private const val PYTHON_BUNDLE_VERSION = "3.14.11-1"
    private const val PYTHON_LIB_DIR = "lib/python3.14"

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
        val nativeLibraryDir =
            context.applicationInfo.nativeLibraryDir?.takeIf { it.isNotBlank() }
        setenv("HOME", homeDir)
        setenv("PI_CONFIG_DIR", File(files, "aragent"))
        setenv("PREFIX", prefixDir)
        setenv("TMPDIR", tmpDir)
        setenv("TMP", tmpDir)
        setenv("TEMP", tmpDir)
        ensureExecutableDir(binDir)
        ensureExecutableDir(usrBinDir)
        ensureExecutableDir(localBinDir)
        provisionPythonBundle(context, prefixDir)
        refreshRuntimeSymlinks(binDir, nativeLibraryDir)
        setenv("PYTHONHOME", prefixDir)
        prependPathEnv(
            "PYTHONPATH",
            nativeLibraryDir,
            File(prefixDir, "$PYTHON_LIB_DIR/lib-dynload").absolutePath,
        )
        prependPathEnv("LD_LIBRARY_PATH", nativeLibraryDir)
        setEnvIfAbsent("SHELL", "/system/bin/sh")
        setEnvIfAbsent("TERM", "xterm-256color")
        setEnvIfAbsent("LANG", "C.UTF-8")
        val pathEntries = buildList {
            nativeLibraryDir?.let(::add)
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
        val result = initRuntime(configJson, FrameSinkBridge)
        NativeLog.i("AragentJni.startRuntime: result=$result")
        return result
    }

    private fun provisionPythonBundle(context: Context, prefixDir: File) {
        val stdlibDir = File(prefixDir, PYTHON_LIB_DIR)
        val marker = File(prefixDir, ".python314.version")
        if (
            marker.isFile &&
            stdlibDir.isDirectory &&
            marker.readText().trim() == PYTHON_BUNDLE_VERSION
        ) {
            return
        }
        val stagingDir = File(prefixDir, "$PYTHON_LIB_DIR.extracting")
        stagingDir.deleteRecursively()
        if (!stagingDir.mkdirs() && !stagingDir.isDirectory) {
            NativeLog.w("AragentJni: cannot create ${stagingDir.absolutePath}")
            return
        }
        val extracted =
            try {
                context.assets.open(PYTHON_BUNDLE_ASSET).use { input ->
                    ZipInputStream(BufferedInputStream(input)).use { zip ->
                        extractZipEntries(zip, stagingDir)
                    }
                }
                true
            } catch (_: FileNotFoundException) {
                NativeLog.i("AragentJni: no $PYTHON_BUNDLE_ASSET asset; Python eval stays unavailable")
                false
            } catch (error: IOException) {
                NativeLog.w("AragentJni: failed to extract $PYTHON_BUNDLE_ASSET", error)
                false
            }
        if (!extracted) {
            stagingDir.deleteRecursively()
            return
        }
        val installed =
            runCatching {
                stdlibDir.deleteRecursively()
                if (!stagingDir.renameTo(stdlibDir)) {
                    stagingDir.copyRecursively(stdlibDir, overwrite = true)
                    stagingDir.deleteRecursively()
                }
                marker.writeText(PYTHON_BUNDLE_VERSION)
            }.isSuccess
        if (!installed) {
            NativeLog.w("AragentJni: failed to install Python stdlib into ${stdlibDir.absolutePath}")
        }
    }

    private fun extractZipEntries(zip: ZipInputStream, destination: File) {
        val root = destination.canonicalPath + File.separator
        while (true) {
            val entry = zip.nextEntry ?: break
            val name = entry.name
            if (name.isNullOrBlank()) {
                zip.closeEntry()
                continue
            }
            val target = File(destination, name).canonicalFile
            if (!target.path.startsWith(root)) {
                throw IOException("unsafe zip entry: $name")
            }
            if (entry.isDirectory) {
                target.mkdirs()
            } else {
                target.parentFile?.mkdirs()
                target.outputStream().use { output -> zip.copyTo(output) }
            }
            zip.closeEntry()
        }
    }

    private fun refreshRuntimeSymlinks(binDir: File, nativeLibraryDir: String?) {
        if (nativeLibraryDir.isNullOrBlank()) return
        linkRuntime(binDir, "python3", File(nativeLibraryDir, "libaragent_py.so"))
        linkRuntime(binDir, "qjs", File(nativeLibraryDir, "libaragent_qjs.so"))
    }

    private fun linkRuntime(binDir: File, alias: String, target: File) {
        if (!target.isFile) return
        val link = File(binDir, alias)
        runCatching {
            Files.deleteIfExists(link.toPath())
            Os.symlink(target.absolutePath, link.absolutePath)
        }.onFailure { error ->
            NativeLog.w("AragentJni: cannot link ${link.absolutePath} -> ${target.absolutePath}", error)
        }
    }

    private fun prependPathEnv(name: String, vararg entries: String?) {
        val paths = LinkedHashSet<String>()
        entries.filterNotNull().filterTo(paths) { it.isNotBlank() }
        Os.getenv(name)
            ?.split(':')
            ?.filterTo(paths) { it.isNotBlank() }
        Os.setenv(name, paths.joinToString(":"), true)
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

    private object FrameSinkBridge : FrameSink {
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
