package dev.aragent.feature.router

import dev.aragent.core.data.router.RouterConfigFactory
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull

internal data class RouterStatusSnapshot(
    val status: String,
    val baseUrl: String?,
    val panelUrl: String?,
    val callbackPorts: List<OAuthCallbackPort>,
)

/**
 * Parses a router status payload without trusting its shape. One malformed
 * callback entry is skipped instead of discarding the whole status.
 */
internal object RouterStatusParser {

    fun parse(
        element: JsonElement,
        expectedPort: Int = RouterConfigFactory.DEFAULT_PORT,
    ): RouterStatusSnapshot? {
        val objectValue = element as? JsonObject ?: return null
        val status = objectValue.string("status") ?: "unknown"
        val baseUrl = if (status == "running") {
            objectValue.string("baseUrl")?.takeIf { it.isNotBlank() }
        } else {
            null
        }
        val callbackPorts = (objectValue["callbackPorts"] as? JsonArray)
            .orEmpty()
            .mapNotNull(::parseCallbackPort)
        return RouterStatusSnapshot(
            status = status,
            baseUrl = baseUrl,
            panelUrl = baseUrl?.let { RouterUrlGuard.panelUrl(it, expectedPort) },
            callbackPorts = callbackPorts,
        )
    }

    private fun parseCallbackPort(element: JsonElement): OAuthCallbackPort? {
        val objectValue = element as? JsonObject ?: return null
        val provider = objectValue.string("provider") ?: return null
        val port = (objectValue["port"] as? JsonPrimitive)?.intOrNull ?: return null
        val bound = (objectValue["bound"] as? JsonPrimitive)?.booleanOrNull == true
        val error = objectValue.string("error")
        return OAuthCallbackPort(
            provider = provider,
            port = port,
            bound = bound,
            error = error,
        )
    }

    private fun JsonObject.string(key: String): String? =
        (this[key] as? JsonPrimitive)?.contentOrNull
}
