package dev.aragent.core.nativebridge

import dev.aragent.core.diagnostics.DiagLog
import dev.aragent.core.diagnostics.DiagProc
import java.io.File

/**
 * Lightweight logging facade for `:core:router-bridge` and legacy
 * `:core:native` services and JNI wrappers. Public because it is shared
 * across modules (agent-app, `:core:native`).
 *
 * Records are delegated to [DiagLog], which writes per-process NDJSON under
 * `<filesDir>/logs/current/<stream>.jsonl` (one file per process, no
 * cross-process locking). [init] derives the diagnostics root from the legacy
 * log path and selects the process stream from its name; it is a no-op when
 * [DiagLog] was already initialized by the application process owner.
 */
object NativeLog {
    const val TAG = "AragentSvc"

    private const val MODULE = "nativebridge"
    private const val EVENT_DEBUG = "native.d"
    private const val EVENT_INFO = "native.i"
    private const val EVENT_WARN = "native.w"
    private const val EVENT_ERROR = "native.e"

    /**
     * Initialize diagnostics for the process that owns [logFile]; safe to
     * call more than once (first initialization wins inside [DiagLog]).
     */
    fun init(logFile: File) {
        val proc = if (logFile.name.contains("router", ignoreCase = true)) {
            DiagProc.ROUTER_SVC
        } else {
            DiagProc.SERVER_KT
        }
        val parent = logFile.parentFile
        val filesDir = when {
            parent == null -> File(".")
            parent.name == "logs" -> parent.parentFile ?: parent
            else -> parent
        }
        DiagLog.init(filesDir, proc)
    }

    fun d(message: String) = DiagLog.d(MODULE, EVENT_DEBUG, message)

    fun i(message: String) = DiagLog.i(MODULE, EVENT_INFO, message)

    fun w(message: String, error: Throwable? = null) =
        DiagLog.w(MODULE, EVENT_WARN, message, throwable = error)

    fun e(message: String, error: Throwable? = null) =
        DiagLog.e(MODULE, EVENT_ERROR, message, throwable = error)
}
