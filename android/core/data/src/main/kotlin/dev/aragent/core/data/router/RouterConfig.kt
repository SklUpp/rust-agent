package dev.aragent.core.data.router

import dev.aragent.core.data.rpc.RpcJson
import kotlinx.serialization.EncodeDefault
import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.add
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonArray
import kotlinx.serialization.json.putJsonObject
import java.io.File
import java.net.URI
/**
 * Builds the envelope accepted by `RouterJni.nativeStartRouter`.
 * The Go router owns `config.yaml`, `static/management.html` and `auth-dir`;
 * Kotlin only supplies the state directory and the hardened config object.
 */
object RouterConfigFactory {
    const val DEFAULT_PORT = 8199

    fun build(
        stateDir: File,
        apiKey: String,
        managementSecret: String,
        port: Int = DEFAULT_PORT,
        fallbackDns: List<String> = emptyList(),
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
            if (fallbackDns.isNotEmpty()) {
                put("fallbackDNS", buildJsonArray { fallbackDns.forEach { dns -> add(dns) } })
            }
            put("config", config)
        }.toString()
    }
}

/** Runtime config for `AragentJni.initRuntime` (camelCase contract with P2). */
@OptIn(ExperimentalSerializationApi::class)
@Serializable
data class RuntimeConfig(
    val workspaceDir: String,
    val configDir: String,
    val agentDb: String? = null,
    val sessionsDir: String? = null,
    /** Rotating log destination; defaults natively to `<configDir>/../logs`. */
    val logDir: String? = null,
    val routerBaseUrl: String,
    val apiKey: String,
    val managementSecret: String? = null,
    val routerStateDir: String? = null,
    val model: String? = null,
    val provider: String? = null,
    val thinking: String? = null,
    @EncodeDefault(EncodeDefault.Mode.ALWAYS)
    val approvalMode: String = "yolo",
    val maxTurns: Int = 0,
    val maxTimeMs: Long = 0,
    val noSession: Boolean = false,
    val sessionId: String? = null,
) {
    fun toJson(): String = RpcJson.encodeToString(serializer(), this)
}

/** Appends the OpenAI-compatible path to the router's advertised base URL. */
fun openAiBaseUrl(routerBaseUrl: String): String = routerBaseUrl.trimEnd('/') + "/v1"

/** Extracts `baseUrl` only when the router reports `status: running` on loopback HTTP. */
fun routerBaseUrl(statusJson: String): String? = runCatching {
    val objectValue = RpcJson.parseToJsonElement(statusJson) as? JsonObject ?: return@runCatching null
    if (objectValue["status"]?.jsonPrimitive?.contentOrNull != "running") return@runCatching null
    val raw = objectValue["baseUrl"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }
        ?: return@runCatching null
    val uri = URI(raw)
    val host = uri.host?.lowercase()
    if (uri.scheme?.lowercase() != "http" || (host != "127.0.0.1" && host != "localhost")) {
        return@runCatching null
    }
    raw
}.getOrNull()
