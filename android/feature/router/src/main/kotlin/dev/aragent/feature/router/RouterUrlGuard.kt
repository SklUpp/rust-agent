package dev.aragent.feature.router

import java.net.URI

/** Loopback-only policy for the embedded router panel. */
object RouterUrlGuard {
    private val LOOPBACK_HOSTS = setOf("127.0.0.1", "localhost", "::1", "[::1]")

    fun isLoopbackHttp(url: String): Boolean = runCatching {
        val uri = URI(url)
        uri.scheme.equals("http", ignoreCase = true) && uri.host in LOOPBACK_HOSTS
    }.getOrDefault(false)

    fun isHttps(url: String): Boolean = runCatching {
        URI(url).scheme.equals("https", ignoreCase = true)
    }.getOrDefault(false)

    fun panelUrl(baseUrl: String): String = baseUrl.trimEnd('/') + "/management.html"
}
