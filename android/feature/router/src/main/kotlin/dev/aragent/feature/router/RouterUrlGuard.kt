package dev.aragent.feature.router

import java.net.URI
import java.util.Locale

/** Loopback-only policy for the embedded router panel. */
object RouterUrlGuard {
    private val LOOPBACK_HOSTS = setOf("127.0.0.1", "localhost", "::1", "[::1]")

    fun host(url: String): String? = runCatching {
        URI(url).host?.lowercase(Locale.ROOT)
    }.getOrNull()

    fun isLoopback(url: String): Boolean = host(url)?.let { it in LOOPBACK_HOSTS } == true

    fun isLoopbackHttp(url: String): Boolean = runCatching {
        URI(url).scheme.equals("http", ignoreCase = true) && isLoopback(url)
    }.getOrDefault(false)

    /** External browser links only; loopback https stays inside the WebView. */
    fun isExternalHttps(url: String): Boolean = runCatching {
        URI(url).scheme.equals("https", ignoreCase = true) && !isLoopback(url)
    }.getOrDefault(false)

    /**
     * Pins the panel to the router's loopback host, port and management path.
     * Returns null when [baseUrl] is not a loopback http URL.
     */
    fun panelUrl(baseUrl: String): String? = runCatching {
        val uri = URI(baseUrl.trimEnd('/'))
        if (!uri.scheme.equals("http", ignoreCase = true)) return@runCatching null
        val host = uri.host?.lowercase(Locale.ROOT) ?: return@runCatching null
        if (host !in LOOPBACK_HOSTS) return@runCatching null
        val authorityHost = if (host.contains(':') && !host.startsWith("[")) "[$host]" else host
        val port = if (uri.port >= 0) ":${uri.port}" else ""
        "http://$authorityHost$port/management.html"
    }.getOrNull()

    /** True only for the exact panel URL derived from [baseUrl]. */
    fun isAllowedPanelUrl(url: String, baseUrl: String): Boolean {
        val expected = panelUrl(baseUrl) ?: return false
        val actual = runCatching { URI(url).normalize().toString() }.getOrNull() ?: return false
        return actual == expected
    }
}
