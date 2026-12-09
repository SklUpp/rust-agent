package dev.aragent.core.data.log

import android.util.Log
import java.io.File
import java.time.Instant
import java.time.ZoneOffset
import java.time.format.DateTimeFormatter

/**
 * Shared logcat helper for data, app, and feature modules.
 *
 * Swallows [RuntimeException] when invoked under JVM unit tests where
 * `android.util.Log` is unmocked, redacts bearer/API tokens, and installs a
 * process-wide uncaught-exception logger from application startup.
 *
 * After [init] every redacted line is also kept in a bounded in-memory ring
 * (last [RING_CAPACITY] lines) and appended to a rotating
 * `<logsDir>/app.log` (1 MiB cap, rotated to `app.log.1`). Both sinks are
 * disabled until [init] runs, which keeps host JVM unit tests side-effect free.
 */
object AragentLog {
    const val TAG_APP = "AragentApp"
    const val TAG_REPO = "AragentRepo"
    const val TAG_UI = "AragentUI"
    const val TAG_WEB = "AragentWeb"

    /** File name shared with [LogSnapshotRepository]. */
    internal const val APP_LOG_FILE = "app.log"
    private const val ROTATED_SUFFIX = ".1"
    private const val MAX_LOG_BYTES = 1024L * 1024L
    private const val RING_CAPACITY = 1000

    private val bearerRegex = Regex("""(?i)(authorization:\s*bearer\s+|bearer\s+)([^\s"';]+)""")
    private val skRegex = Regex("""\bsk-[A-Za-z0-9._-]{8,}""")
    private val apiKeyJsonRegex = Regex("""("apiKey"\s*:\s*")([^"]*)(")""")
    private val mgmtSecretJsonRegex = Regex("""("managementSecret"\s*:\s*")([^"]*)(")""")

    private val timeFormat = DateTimeFormatter
        .ofPattern("yyyy-MM-dd HH:mm:ss.SSS")
        .withZone(ZoneOffset.UTC)

    private val lock = Any()
    private val ring = ArrayDeque<String>(RING_CAPACITY)

    @Volatile
    private var logsDir: File? = null

    /** Start file logging into `logsDir`; safe to call more than once. */
    fun init(logsDir: File) {
        synchronized(lock) {
            this.logsDir = logsDir
            runCatching {
                logsDir.mkdirs()
                rotateIfNeeded(File(logsDir, APP_LOG_FILE))
            }
        }
    }

    /** Most recent redacted lines, oldest first. Empty when [init] never ran. */
    fun recentLines(limit: Int = RING_CAPACITY): List<String> = synchronized(lock) {
        if (limit >= ring.size) ring.toList() else ring.toList().takeLast(limit.coerceAtLeast(0))
    }

    /** Clear the in-memory ring and both `app.log` segments. */
    fun clearLog() {
        synchronized(lock) {
            ring.clear()
            logsDir?.let { dir ->
                runCatching { File(dir, APP_LOG_FILE).delete() }
                runCatching { File(dir, APP_LOG_FILE + ROTATED_SUFFIX).delete() }
            }
        }
    }

    fun d(tag: String, message: String) = emit(Log.DEBUG, tag, message)

    fun i(tag: String, message: String) = emit(Log.INFO, tag, message)

    fun w(tag: String, message: String, error: Throwable? = null) = emit(Log.WARN, tag, message, error)

    fun e(tag: String, message: String, error: Throwable? = null) = emit(Log.ERROR, tag, message, error)

    fun redact(message: String): String {
        var result = bearerRegex.replace(message, "$1<redacted>")
        result = skRegex.replace(result, "sk-<redacted>")
        result = apiKeyJsonRegex.replace(result, "$1<redacted>$3")
        result = mgmtSecretJsonRegex.replace(result, "$1<redacted>$3")
        return result
    }

    fun installUncaughtExceptionHandler() {
        val previous = Thread.getDefaultUncaughtExceptionHandler()
        if (previous is LoggingUncaughtHandler) return
        Thread.setDefaultUncaughtExceptionHandler(LoggingUncaughtHandler(previous))
    }

    private fun emit(priority: Int, tag: String, message: String, error: Throwable? = null) {
        val safe = redact(message)
        val stack = error?.let { redact(stackTrace(it)) }
        val body = if (stack != null) "$safe\n$stack" else safe
        val line = "${timestamp()} [${priorityLabel(priority)}] [$tag] ${body.replace('\n', ' ')}"

        synchronized(lock) {
            if (ring.size == RING_CAPACITY) ring.removeFirst()
            ring.addLast(line)
            persist(line)
        }

        try {
            Log.println(priority, tag, body)
        } catch (_: RuntimeException) {
            // Host JVM unit tests without Robolectric / returnDefaultValues.
        }
    }

    private fun persist(line: String) {
        val dir = logsDir ?: return
        runCatching {
            dir.mkdirs()
            val file = File(dir, APP_LOG_FILE)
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

    private fun stackTrace(error: Throwable): String =
        runCatching { Log.getStackTraceString(error) }.getOrDefault(error.toString())

    private class LoggingUncaughtHandler(
        private val delegate: Thread.UncaughtExceptionHandler?,
    ) : Thread.UncaughtExceptionHandler {
        override fun uncaughtException(thread: Thread, throwable: Throwable) {
            e(TAG_APP, "Uncaught exception on thread=${thread.name}", throwable)
            delegate?.uncaughtException(thread, throwable)
        }
    }
}
