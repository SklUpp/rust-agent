package dev.aragent.feature.router

import dev.aragent.core.data.router.RouterConfigFactory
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
     * Pins the panel to the router's loopback host, expected port and fixed
     * management path. Returns null for anything else, including a mismatched
     * advertised port.
     */
    fun panelUrl(
        baseUrl: String,
        expectedPort: Int = RouterConfigFactory.DEFAULT_PORT,
    ): String? = runCatching {
        val uri = URI(baseUrl.trimEnd('/'))
        if (!uri.scheme.equals("http", ignoreCase = true)) return@runCatching null
        if (uri.port != expectedPort) return@runCatching null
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
        expectedPort: Int = RouterConfigFactory.DEFAULT_PORT,
    ): Boolean = runCatching {
        val uri = URI(url)
        if (!uri.scheme.equals("http", ignoreCase = true)) return@runCatching false
        if (uri.port != expectedPort) return@runCatching false
        if (uri.rawPath != PANEL_PATH) return@runCatching false
        if (uri.rawQuery != null || uri.rawFragment != null || uri.userInfo != null) {
            return@runCatching false
        }
        uri.host?.lowercase(Locale.ROOT)?.let { it in LOOPBACK_HOSTS } == true
    }.getOrDefault(false)
    /**
     * True for in-panel SPA navigation on the loopback management page, including
     * `HashRouter` fragments like `/management.html#/oauth`.
     */
    fun isLocalManagementNavigation(
        url: String,
        expectedPort: Int = RouterConfigFactory.DEFAULT_PORT,
    ): Boolean = runCatching {
        val uri = URI(url)
        if (!uri.scheme.equals("http", ignoreCase = true)) return@runCatching false
        if (uri.port != expectedPort) return@runCatching false
        if (uri.rawPath != PANEL_PATH) return@runCatching false
        if (uri.userInfo != null) return@runCatching false
        uri.host?.lowercase(Locale.ROOT)?.let { it in LOOPBACK_HOSTS } == true
    }.getOrDefault(false)

    private const val PANEL_PATH = "/management.html"
}
