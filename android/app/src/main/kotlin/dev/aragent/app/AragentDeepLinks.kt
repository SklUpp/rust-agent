package dev.aragent.app

import java.net.URI
import java.net.URLDecoder

/** Parsed form of an `aragent://` intent URI. */
sealed interface AragentDeepLink {

    /** One of the four top-level destinations; [route] matches `Route.route`. */
    data class Destination(val route: String) : AragentDeepLink

    /** Settings sheet, optionally opening a specific tab id. */
    data class Settings(val tab: String?) : AragentDeepLink

    /** Session links are deferred in this wave: they route to the Sessions tab. */
    data class Session(val sessionId: String) : AragentDeepLink
}

/**
 * Pure parser for the `aragent://` scheme declared by the launcher activity.
 *
 * Accepted forms: `aragent://chat|projects|sessions|router`,
 * `aragent://settings[?tab=<id>]`, `aragent://session/<id>` and the opaque
 * `aragent:chat`. Unknown targets return `null` so callers keep the default
 * destination.
 */
object AragentDeepLinks {

    const val SCHEME = "aragent"

    private const val HOST_SETTINGS = "settings"
    private const val HOST_SESSION = "session"
    private val destinations = setOf("chat", "projects", "sessions", "router")

    fun parse(raw: String?): AragentDeepLink? {
        val value = raw?.trim().orEmpty()
        if (value.isEmpty()) return null
        val uri = runCatching { URI(value) }.getOrNull() ?: return null
        if (!uri.scheme.equals(SCHEME, ignoreCase = true)) return null

        val segments = buildList {
            uri.host?.trim()?.takeIf { it.isNotEmpty() }?.let(::add)
            uri.path.orEmpty().split('/').forEach { segment ->
                segment.trim().takeIf { it.isNotEmpty() }?.let(::add)
            }
            if (uri.isOpaque) {
                uri.schemeSpecificPart.split('/').forEach { segment ->
                    segment.trim().takeIf { it.isNotEmpty() }?.let(::add)
                }
            }
        }
        val target = segments.firstOrNull()?.lowercase() ?: return null
        return when {
            target == HOST_SETTINGS -> AragentDeepLink.Settings(queryParameter(uri.rawQuery, "tab"))
            target == HOST_SESSION -> segments.getOrNull(1)?.let { AragentDeepLink.Session(it) }
            target in destinations -> AragentDeepLink.Destination(target)
            else -> null
        }
    }

    private fun queryParameter(rawQuery: String?, name: String): String? {
        val query = rawQuery ?: return null
        return query.split('&').firstNotNullOfOrNull { pair ->
            val separator = pair.indexOf('=')
            val key = if (separator >= 0) pair.substring(0, separator) else pair
            if (decode(key) != name) return@firstNotNullOfOrNull null
            decode(if (separator >= 0) pair.substring(separator + 1) else "")
                .trim()
                .takeIf { it.isNotEmpty() }
        }
    }

    private fun decode(value: String): String =
        runCatching { URLDecoder.decode(value, "UTF-8") }.getOrDefault(value)
}
