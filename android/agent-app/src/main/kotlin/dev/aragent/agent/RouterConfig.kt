package dev.aragent.agent

import java.io.File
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

/** Router envelope consumed by `RouterJni.nativeStartRouter`. */
internal object RouterConfig {
    const val DEFAULT_PORT = 8299
    const val LOOPBACK_HOST = "127.0.0.1"

    /** Known loopback URL used to initialize the server before the router is ready. */
    fun defaultBaseUrl(port: Int = DEFAULT_PORT): String {
        require(port in 1..65535) { "invalid router port" }
        return "http://$LOOPBACK_HOST:$port"
    }

    fun build(
        stateDir: File,
        apiKey: String,
        managementSecret: String,
        port: Int = DEFAULT_PORT,
        openCodeKey: String = "",
    ): String {
        require(stateDir.isAbsolute) { "stateDir must be absolute" }
        require(port in 1..65535) { "invalid router port" }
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
            put("config", config)
            put("openCodeKey", openCodeKey)
        }.toString()
    }

    /** Returns the loopback base URL from a router status response. */
    fun baseUrl(statusJson: String): String? = runCatching {
        val root = Json.parseToJsonElement(statusJson) as? JsonObject ?: return@runCatching null
        if (root["status"]?.jsonPrimitive?.contentOrNull != "running") return@runCatching null
        val baseUrl = root["baseUrl"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }
            ?: return@runCatching null
        val uri = java.net.URI(baseUrl)
        val host = uri.host?.lowercase()
        if (uri.scheme?.lowercase() != "http" || (host != "127.0.0.1" && host != "localhost")) {
            return@runCatching null
        }
        baseUrl.trimEnd('/')
    }.getOrNull()
}
