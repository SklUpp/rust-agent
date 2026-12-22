package dev.aragent.core.nativebridge

/** Wire constants for the `:router` Messenger IPC. */
object RouterIpc {
    const val MSG_START_ROUTER = 1
    const val MSG_STOP_ROUTER = 2
    const val MSG_ROUTER_STATUS = 3

    const val KEY_CONFIG = "config"
    const val KEY_OPENCODE_KEY = "openCodeKey"
    const val KEY_RESULT = "result"
    const val KEY_RESULT_INT = "resultInt"

    const val ERROR_LIBRARY = """{"status":"error","error":"router native library unavailable"}"""
    const val ERROR_DISCONNECTED = """{"status":"error","error":"router service disconnected"}"""
    const val ERROR_TIMEOUT = """{"status":"error","error":"router request timed out"}"""
}
