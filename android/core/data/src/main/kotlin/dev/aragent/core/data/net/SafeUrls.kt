package dev.aragent.core.data.net

/**
 * True only for an absolute HTTPS URL with a non-blank host.
 *
 * Rejects `javascript:`, `file:`, `intent:`, `http:` and other schemes, as well
 * as URLs with whitespace/control characters, before any intent is launched.
 */
fun isSafeHttpsUrl(url: String): Boolean {
    val trimmed = url.trim()
    if (!trimmed.startsWith("https://", ignoreCase = true)) return false
    if (trimmed.any { it.isWhitespace() || it.isISOControl() }) return false
    val uri = runCatching { java.net.URI(trimmed) }.getOrNull() ?: return false
    if (!"https".equals(uri.scheme, ignoreCase = true)) return false
    if (uri.userInfo != null) return false
    return !uri.host.isNullOrBlank()
}
