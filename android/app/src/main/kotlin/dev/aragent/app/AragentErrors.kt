package dev.aragent.app

/**
 * Message extraction for user-visible failures.
 *
 * RPC and I/O exceptions often carry no message (or a blank one), so the type
 * name is the last diagnostic before the caller's generic fallback.
 */
object AragentErrors {

    fun message(error: Throwable, fallback: String): String =
        error.message?.takeIf(String::isNotBlank)
            ?: error::class.simpleName?.takeIf(String::isNotBlank)
            ?: fallback
}
