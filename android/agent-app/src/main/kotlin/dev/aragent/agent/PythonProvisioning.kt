package dev.aragent.agent

import android.content.Context
import android.system.Os
import dev.aragent.core.nativebridge.NativeLog
import java.io.BufferedInputStream
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.nio.file.Files
import java.util.zip.ZipInputStream

/**
 * Stages the bundled CPython eval runtime for the standalone agent app.
 *
 * Ported from `AragentJni.initialize` (`android/core/native`): extract the
 * `python314.zip` stdlib asset into `filesDir/usr/lib/python3.14`, symlink
 * `filesDir/bin/python3` (and `qjs`) to the PIE launchers in
 * `nativeLibraryDir`, and export `PREFIX`/`PYTHONHOME`/`PYTHONPATH`/
 * `LD_LIBRARY_PATH` plus a PATH with `filesDir/bin` prepended so the Rust
 * `python3` eval invocation resolves the bundled interpreter. Must run in
 * the `:server` process before `AgentNative.initRuntime` — the env vars are
 * process-global and are read by the native shell when it spawns commands.
 *
 * No-op when the CI-staged artifacts are absent (dev builds assembled
 * without them): nothing is extracted, linked, or exported, and eval simply
 * reports the bundled interpreter as unavailable.
 */
internal object PythonProvisioning {
    private const val PYTHON_BUNDLE_ASSET = "python314.zip"
    private const val PYTHON_BUNDLE_VERSION = "3.14.11-1"
    private const val PYTHON_LIB_DIR = "lib/python3.14"

    /** Outcome of the bundled-stdlib staging step. [FAILED] (asset
     *  present but extraction/install failed) must stay unlatched so a
     *  later [provision] call retries; [ABSENT] is a legitimate
     *  dev-build no-op. */
    internal enum class PythonBundleResult { INSTALLED, ABSENT, FAILED }

    /** Ready-latch rule for [done]: installed bundle always latches;
     *  absent bundle latches only as the no-interpreter no-op;
     *  extraction failure never latches. Pure (unit-testable). */
    internal fun shouldMarkDone(hasInterpreter: Boolean, bundle: PythonBundleResult): Boolean =
        when (bundle) {
            PythonBundleResult.INSTALLED -> true
            PythonBundleResult.ABSENT -> !hasInterpreter
            PythonBundleResult.FAILED -> false
        }

    @Volatile
    private var done = false

    @Synchronized
    fun provision(context: Context) {
        if (done) return
        val appContext = context.applicationContext
        val files = appContext.filesDir
        val binDir = File(files, "bin")
        val prefixDir = File(files, "usr")
        val usrBinDir = File(prefixDir, "bin")
        val nativeLibraryDir =
            appContext.applicationInfo.nativeLibraryDir?.takeIf { it.isNotBlank() }
        val hasInterpreter = File(nativeLibraryDir ?: "", "libaragent_py.so").isFile
        val bundle = provisionPythonBundle(appContext, prefixDir)
        val hasStdlib = bundle == PythonBundleResult.INSTALLED
        if (!hasInterpreter && !hasStdlib) {
            NativeLog.i(
                "PythonProvisioning: no bundled Python (libaragent_py.so/$PYTHON_BUNDLE_ASSET absent, bundle=$bundle); provisioning is a no-op",
            )
            if (shouldMarkDone(hasInterpreter, bundle)) {
                done = true
            }
            return
        }
        ensureExecutableDir(binDir)
        ensureExecutableDir(usrBinDir)
        refreshRuntimeSymlinks(binDir, nativeLibraryDir)
        setenv("PREFIX", prefixDir)
        setenv("PYTHONHOME", prefixDir)
        prependPathEnv(
            "PYTHONPATH",
            nativeLibraryDir,
            File(prefixDir, "$PYTHON_LIB_DIR/lib-dynload").absolutePath,
        )
        prependPathEnv("LD_LIBRARY_PATH", nativeLibraryDir)
        val pathEntries = buildList {
            add(binDir.absolutePath)
            nativeLibraryDir?.let(::add)
            add("/system/bin")
            add("/system/xbin")
            add(usrBinDir.absolutePath)
            Os.getenv("PATH")
                ?.split(':')
                ?.filter { it.isNotBlank() }
                ?.forEach(::add)
        }.distinct()
        val resolvedPath = pathEntries.joinToString(":")
        Os.setenv("PATH", resolvedPath, true)
        if (shouldMarkDone(hasInterpreter, bundle)) {
            done = true
            NativeLog.i(
                "PythonProvisioning: ready prefix=${prefixDir.absolutePath} path=$resolvedPath",
            )
        } else {
            NativeLog.w(
                "PythonProvisioning: bundle=$bundle hasInterpreter=$hasInterpreter; not marking done, next provision() retries",
            )
        }
    }

    private fun provisionPythonBundle(context: Context, prefixDir: File): PythonBundleResult {
        val stdlibDir = File(prefixDir, PYTHON_LIB_DIR)
        val marker = File(prefixDir, ".python314.version")
        val alreadyInstalled =
            marker.isFile &&
                stdlibDir.isDirectory &&
                runCatching { marker.readText().trim() }.getOrDefault("") == PYTHON_BUNDLE_VERSION
        if (alreadyInstalled) return PythonBundleResult.INSTALLED
        val stagingDir = File(prefixDir, "$PYTHON_LIB_DIR.extracting")
        stagingDir.deleteRecursively()
        if (!stagingDir.mkdirs() && !stagingDir.isDirectory) {
            NativeLog.w("PythonProvisioning: cannot create ${stagingDir.absolutePath}")
            return PythonBundleResult.FAILED
        }
        val bundleResult =
            try {
                context.assets.open(PYTHON_BUNDLE_ASSET).use { input ->
                    ZipInputStream(BufferedInputStream(input)).use { zip ->
                        extractZipEntries(zip, stagingDir)
                    }
                }
                PythonBundleResult.INSTALLED
            } catch (_: FileNotFoundException) {
                NativeLog.i("PythonProvisioning: no $PYTHON_BUNDLE_ASSET asset; Python eval stays unavailable")
                PythonBundleResult.ABSENT
            } catch (error: IOException) {
                NativeLog.w("PythonProvisioning: failed to extract $PYTHON_BUNDLE_ASSET", error)
                PythonBundleResult.FAILED
            }
        if (bundleResult != PythonBundleResult.INSTALLED) {
            stagingDir.deleteRecursively()
            return bundleResult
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
            NativeLog.w("PythonProvisioning: failed to install Python stdlib into ${stdlibDir.absolutePath}")
        }
        return if (installed) PythonBundleResult.INSTALLED else PythonBundleResult.FAILED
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
            NativeLog.w("PythonProvisioning: cannot link ${link.absolutePath} -> ${target.absolutePath}", error)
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
}
