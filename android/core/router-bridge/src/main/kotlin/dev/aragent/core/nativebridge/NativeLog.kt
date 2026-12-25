package dev.aragent.core.nativebridge

import android.util.Log
import java.io.File
import java.time.Instant
import java.time.ZoneOffset
import java.time.format.DateTimeFormatter

/**
 * Lightweight logcat helper for `:core:router-bridge` and legacy
 * `:core:native` services and JNI wrappers. Public because it is shared
 * across modules (agent-app, `:core:native`).
 *
 * After [init] lines are also appended to a rotating file (1 MiB cap, `.1`
 * segment). Each service points [init] at its own file so the app viewer can
 * attribute `native.log` to the agent process and `router-svc.log` to the
 * dedicated `:router` process.
 */
object NativeLog {
    const val TAG = "AragentSvc"

    private const val MAX_LOG_BYTES = 1024L * 1024L
    private const val ROTATED_SUFFIX = ".1"

    private val lock = Any()
    private val timeFormat = DateTimeFormatter
        .ofPattern("yyyy-MM-dd HH:mm:ss.SSS")
        .withZone(ZoneOffset.UTC)

    @Volatile
    private var logFile: File? = null

    /** Persist subsequent lines to [logFile]; safe to call more than once. */
    fun init(logFile: File) {
        synchronized(lock) {
            this.logFile = logFile
            runCatching {
                logFile.parentFile?.mkdirs()
                rotateIfNeeded(logFile)
            }
        }
    }

    fun d(message: String) = emit(Log.DEBUG, message)

    fun i(message: String) = emit(Log.INFO, message)

    fun w(message: String, error: Throwable? = null) = emit(Log.WARN, message, error)

    fun e(message: String, error: Throwable? = null) = emit(Log.ERROR, message, error)

    private fun emit(priority: Int, message: String, error: Throwable? = null) {
        val stack = error?.let { runCatching { Log.getStackTraceString(it) }.getOrDefault(it.toString()) }
        val body = if (stack != null) "$message\n$stack" else message
        val line = "${timestamp()} [${priorityLabel(priority)}] [$TAG] ${body.replace('\n', ' ')}"

        synchronized(lock) {
            persist(line)
        }

        try {
            Log.println(priority, TAG, body)
        } catch (_: RuntimeException) {
            // Host JVM unit tests without Robolectric / returnDefaultValues.
        }
    }

    private fun persist(line: String) {
        val file = logFile ?: return
        runCatching {
            file.parentFile?.mkdirs()
            rotateIfNeeded(file)
            file.appendText(line + "\n", Charsets.UTF_8)
        }
    }

    private fun rotateIfNeeded(file: File) {
        if (!file.isFile || file.length() < MAX_LOG_BYTES) return
        val rotated = File(file.parentFile, file.name + ROTATED_SUFFIX)
        rotated.delete()
        file.renameTo(rotated)
    }

    private fun timestamp(): String = "[${timeFormat.format(Instant.now())}]"

    private fun priorityLabel(priority: Int): String = when (priority) {
        Log.DEBUG -> "DEBUG"
        Log.INFO -> "INFO"
        Log.WARN -> "WARN"
        Log.ERROR -> "ERROR"
        else -> "INFO"
    }
}
