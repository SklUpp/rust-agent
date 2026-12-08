package dev.aragent.core.data.log

import android.util.Log

/**
 * Shared logcat helper for data, app, and feature modules.
 *
 * Swallows [RuntimeException] when invoked under JVM unit tests where
 * `android.util.Log` is unmocked, redacts bearer/API tokens, and installs a
 * process-wide uncaught-exception logger from [AragentApplication].
 */
object AragentLog {
    const val TAG_APP = "AragentApp"
    const val TAG_REPO = "AragentRepo"
    const val TAG_UI = "AragentUI"
    const val TAG_WEB = "AragentWeb"

    private val bearerRegex = Regex("""(?i)(authorization:\s*bearer\s+|bearer\s+)([^\s"';]+)""")
    private val skRegex = Regex("""\bsk-[A-Za-z0-9._-]{8,}""")
    private val apiKeyJsonRegex = Regex("""("apiKey"\s*:\s*")([^"]*)(")""")
    private val mgmtSecretJsonRegex = Regex("""("managementSecret"\s*:\s*")([^"]*)(")""")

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
        try {
            val safe = redact(message)
            val body = if (error != null) "$safe\n${redact(Log.getStackTraceString(error))}" else safe
            Log.println(priority, tag, body)
        } catch (_: RuntimeException) {
            // Host JVM unit tests without Robolectric / returnDefaultValues.
        }
    }

    private class LoggingUncaughtHandler(
        private val delegate: Thread.UncaughtExceptionHandler?,
    ) : Thread.UncaughtExceptionHandler {
        override fun uncaughtException(thread: Thread, throwable: Throwable) {
            e(TAG_APP, "Uncaught exception on thread=${thread.name}", throwable)
            delegate?.uncaughtException(thread, throwable)
        }
    }
}
