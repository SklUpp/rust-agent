package dev.aragent.core.routerui

import java.net.URI
import java.util.Locale

/** Loopback-only policy for the embedded router panel. */
object RouterUrlGuard {
    // Intentionally the legacy (:app) router port, not agent-app's 8299:
    // the two stacks use distinct loopback ports (see RouterConfigs), and
    // agent-app passes its AGENT_ROUTER_PORT=8299 explicitly everywhere.
    // Do not "align" this to 8299 — that would break the legacy panel guard.
    const val DEFAULT_PORT = 8199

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
     * Pins the panel to the router's loopback host, expected port and fixed
     * management path. Returns null for anything else, including a mismatched
     * advertised port.
     */
    fun panelUrl(
        baseUrl: String,
        expectedPort: Int = DEFAULT_PORT,
    ): String? = runCatching {
        val uri = URI(baseUrl.trimEnd('/'))
        if (!uri.scheme.equals("http", ignoreCase = true)) return@runCatching null
        if (effectivePort(uri) != expectedPort) return@runCatching null
        val host = uri.host?.lowercase(Locale.ROOT) ?: return@runCatching null
        if (host !in LOOPBACK_HOSTS) return@runCatching null
        val authorityHost = if (host.contains(':') && !host.startsWith("[")) "[$host]" else host
        "http://$authorityHost:$expectedPort/management.html"
    }.getOrNull()

    /**
     * True only for `http://<loopback>:<expectedPort>/management.html` with no
     * query, fragment or user info. Used before loading the panel and for every
     * main-frame navigation.
     */
    fun isAllowedPanelUrl(
        url: String,
        expectedPort: Int = DEFAULT_PORT,
    ): Boolean = runCatching {
        val uri = URI(url)
        if (!uri.scheme.equals("http", ignoreCase = true)) return@runCatching false
        if (effectivePort(uri) != expectedPort) return@runCatching false
        if (uri.rawPath != PANEL_PATH) return@runCatching false
        if (uri.rawQuery != null || uri.rawFragment != null || uri.userInfo != null) {
            return@runCatching false
        }
        uri.host?.lowercase(Locale.ROOT)?.let { it in LOOPBACK_HOSTS } == true
    }.getOrDefault(false)
    /**
     * True for any http(s) URL on the expected loopback host and port with no
     * userinfo. Used for subresource interception and bridge trust checks; query
     * strings and fragments are permitted for API calls.
     */
    fun isExpectedOrigin(
        url: String,
        expectedPort: Int = DEFAULT_PORT,
    ): Boolean = runCatching {
        val uri = URI(url)
        val scheme = uri.scheme?.lowercase(Locale.ROOT) ?: return@runCatching false
        if (scheme != "http" && scheme != "https") return@runCatching false
        if (effectivePort(uri) != expectedPort) return@runCatching false
        if (uri.userInfo != null) return@runCatching false
        uri.host?.lowercase(Locale.ROOT)?.let { it in LOOPBACK_HOSTS } == true
    }.getOrDefault(false)

    /**
     * Allowed WebView subresource policy: expected-origin http(s) plus the
     * non-network schemes used by the bundled panel (`data:`, `about:`, `blob:`).
     */
    fun isAllowedSubresourceUrl(
        url: String,
        expectedPort: Int = DEFAULT_PORT,
    ): Boolean {
        val scheme = url.substringBefore(':', "").lowercase(Locale.ROOT)
        return when (scheme) {
            "data", "about", "blob" -> true
            "http", "https" -> isExpectedOrigin(url, expectedPort)
            else -> false
        }
    }

    /**
     * True for in-panel SPA navigation on the loopback management page, including
     * `HashRouter` fragments like `/management.html#/oauth`.
     */
    fun isLocalManagementNavigation(
        url: String,
        expectedPort: Int = DEFAULT_PORT,
    ): Boolean = runCatching {
        val uri = URI(url)
        if (!uri.scheme.equals("http", ignoreCase = true)) return@runCatching false
        if (effectivePort(uri) != expectedPort) return@runCatching false
        if (uri.rawPath != PANEL_PATH) return@runCatching false
        if (uri.userInfo != null) return@runCatching false
        uri.host?.lowercase(Locale.ROOT)?.let { it in LOOPBACK_HOSTS } == true
    }.getOrDefault(false)

    private fun effectivePort(uri: URI): Int {
        if (uri.port != -1) return uri.port
        return when (uri.scheme?.lowercase(Locale.ROOT)) {
            "http" -> 80
            "https" -> 443
            else -> -1
        }
    }

    private const val PANEL_PATH = "/management.html"
}
