package dev.aragent.agent

import android.app.ActivityManager
import android.app.Application
import android.os.Build
import android.os.Process
import dev.aragent.core.diagnostics.DiagLog
import dev.aragent.core.diagnostics.DiagProc

/**
 * UI-process owner of the single [AgentRuntime].
 *
 * The Application object is also created in the `:server` and `:router`
 * processes, so [runtime] must stay lazy: nothing here may connect,
 * start services, load native code, or read preferences in `onCreate`.
 * `onCreate` only initializes diagnostics for the current process:
 * [DiagLog.init] creates the `logs/` directory at most and keeps the writer
 * thread/rotation lazy, so no log I/O runs on the main thread here. It also
 * installs the uncaught-exception crash dumper and forwards [onTrimMemory]
 * to [ProcessDiagnostics].
 * Only the UI process ever accesses [runtime], which is also the only
 * process allowed to touch DataStore (see [AgentPreferences]).
 */
class AragentApplication : Application() {
    val runtime: AgentRuntime by lazy(LazyThreadSafetyMode.SYNCHRONIZED) {
        AndroidAgentRuntime(applicationContext, AgentPreferences(applicationContext))
    }

    override fun onCreate() {
        super.onCreate()
        val proc = detectProc()
        // :agent-app does not enable buildFeatures.buildConfig, so BuildConfig.DEBUG
        // is not generated here; DEBUG logcat mirroring stays off until it is.
        DiagLog.init(filesDir, proc, isDebugBuild = false)
        ProcessDiagnostics.start(this)
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        ProcessDiagnostics.onTrimMemory(level)
    }

    private fun detectProc(): DiagProc {
        val name = currentProcessName()
        return when {
            name.endsWith(":server") -> DiagProc.SERVER_KT
            name.endsWith(":router") -> DiagProc.ROUTER_SVC
            else -> DiagProc.UI
        }
    }

    private fun currentProcessName(): String =
        apiProcessName() ?: listProcessName() ?: cmdlineProcessName() ?: packageName

    private fun apiProcessName(): String? =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            Application.getProcessName()?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    private fun listProcessName(): String? {
        val am = getSystemService(ActivityManager::class.java)
        val pid = Process.myPid()
        val processes = runCatching { am?.runningAppProcesses }.getOrNull().orEmpty()
        return processes.firstOrNull { it.pid == pid }?.processName
    }

    private fun cmdlineProcessName(): String? =
        // Last resort (API 26-27 without a process list): /proc cmdline
        // still carries the ":server"/":router" suffixes.
        runCatching {
            java.io.File("/proc/self/cmdline").readBytes()
                .toString(Charsets.UTF_8).trimEnd('\u0000', '\n', '\r', ' ')
        }.getOrNull()?.takeIf { it.isNotEmpty() }
}
