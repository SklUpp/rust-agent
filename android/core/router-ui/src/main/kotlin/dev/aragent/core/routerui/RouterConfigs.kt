package dev.aragent.core.routerui

import java.io.File
import java.net.URI
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.add
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonArray
import kotlinx.serialization.json.putJsonObject

/**
 * Builds the envelope consumed by `RouterJni.nativeStartRouter`.
 * The Go router owns `config.yaml`, `static/management.html` and `auth-dir`;
 * Kotlin only supplies the state directory and the hardened config object.
 *
 * The port is always explicit — there is no shared default, so the agent
 * app (8299) and the legacy app (8199) cannot drift onto each other's port.
 * Outer key order preserves both apps' historical JSON byte-for-byte:
 * `stateDir, port, fallbackDNS?, config, openCodeKey?`.
 */
object RouterConfigs {

    /** Known loopback URL used to initialize the server before the router is ready. */
    fun defaultBaseUrl(port: Int): String {
        requireValidPort(port)
        return "http://127.0.0.1:$port"
    }

    fun build(
        stateDir: File,
        apiKey: String,
        managementSecret: String,
        port: Int,
        openCodeKey: String? = null,
        fallbackDns: List<String> = emptyList(),
    ): String {
        require(stateDir.isAbsolute) { "stateDir must be absolute" }
        requireValidPort(port)
        require(apiKey.isNotBlank()) { "apiKey must not be blank" }
        require(managementSecret.isNotBlank()) { "managementSecret must not be blank" }

        val config = buildJsonObject {
            put("host", "127.0.0.1")
            put("port", port)
            putJsonArray("api-keys") { add(apiKey) }
            put("request-retry", 0)
            put("logging-to-file", true)
            put("logs-max-total-size-mb", 5)
            putJsonObject("remote-management") {
                put("secret-key", managementSecret)
                put("allow-remote", false)
                put("disable-auto-update-panel", true)
            }
        }
        return buildJsonObject {
            put("stateDir", stateDir.absolutePath)
            put("port", port)
            if (fallbackDns.isNotEmpty()) {
                put("fallbackDNS", buildJsonArray { fallbackDns.forEach { dns -> add(dns) } })
            }
            put("config", config)
            if (openCodeKey != null) {
                put("openCodeKey", openCodeKey)
            }
        }.toString()
    }

    /** Returns the loopback base URL from a router status response. */
    fun baseUrl(statusJson: String): String? = runCatching {
        val root = Json.parseToJsonElement(statusJson) as? JsonObject ?: return@runCatching null
        if (root["status"]?.jsonPrimitive?.contentOrNull != "running") return@runCatching null
        val baseUrl = root["baseUrl"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }
            ?: return@runCatching null
        val uri = URI(baseUrl)
        val host = uri.host?.lowercase()
        if (uri.scheme?.lowercase() != "http" || (host != "127.0.0.1" && host != "localhost")) {
            return@runCatching null
        }
        baseUrl.trimEnd('/')
    }.getOrNull()

    /** Appends the OpenAI-compatible path to the router's advertised base URL. */
    fun openAiBaseUrl(routerBaseUrl: String): String = routerBaseUrl.trimEnd('/') + "/v1"

    private fun requireValidPort(port: Int) {
        require(port in 1..65535) { "invalid router port" }
    }
}
