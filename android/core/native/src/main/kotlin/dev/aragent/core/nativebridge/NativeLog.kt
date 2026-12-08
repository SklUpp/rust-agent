package dev.aragent.core.nativebridge

import android.util.Log

/** Lightweight logcat helper for `:core:native` services and JNI wrappers. */
internal object NativeLog {
    const val TAG = "AragentSvc"

    fun d(message: String) = emit(Log.DEBUG, message)

    fun i(message: String) = emit(Log.INFO, message)

    fun w(message: String, error: Throwable? = null) = emit(Log.WARN, message, error)

    fun e(message: String, error: Throwable? = null) = emit(Log.ERROR, message, error)

    private fun emit(priority: Int, message: String, error: Throwable? = null) {
        try {
            val body = if (error != null) "$message\n${Log.getStackTraceString(error)}" else message
            Log.println(priority, TAG, body)
        } catch (_: RuntimeException) {
            // Host JVM unit tests without Robolectric / returnDefaultValues.
        }
    }
}
