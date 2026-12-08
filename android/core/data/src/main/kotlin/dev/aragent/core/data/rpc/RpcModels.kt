package dev.aragent.core.data.rpc

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

/** JSON configuration shared by every RPC DTO. */
val RpcJson = Json {
    ignoreUnknownKeys = true
    explicitNulls = false
    encodeDefaults = false
    classDiscriminator = "type"
}

@Serializable
data class RpcImage(
    val mimeType: String,
    val data: String,
)

/**
 * Commands accepted by `RpcHost` on the native side. The sealed discriminator
 * is the wire `type` field; null fields are omitted.
 */
@Serializable
sealed interface RpcCommand {
    @Serializable
    @SerialName("prompt")
    data class Prompt(
        val id: String? = null,
        val message: String,
        val images: List<RpcImage>? = null,
        val streamingBehavior: String? = null,
    ) : RpcCommand

    @Serializable
    @SerialName("steer")
    data class Steer(
        val id: String? = null,
        val message: String,
        val images: List<RpcImage>? = null,
    ) : RpcCommand

    @Serializable
    @SerialName("follow_up")
    data class FollowUp(
        val id: String? = null,
        val message: String,
        val images: List<RpcImage>? = null,
    ) : RpcCommand

    @Serializable
    @SerialName("abort")
    data class Abort(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("get_state")
    data class GetState(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("get_messages")
    data class GetMessages(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("new_session")
    data class NewSession(
        val id: String? = null,
        val parentSession: String? = null,
    ) : RpcCommand

    @Serializable
    @SerialName("switch_session")
    data class SwitchSession(
        val id: String? = null,
        val sessionPath: String,
    ) : RpcCommand

    @Serializable
    @SerialName("get_available_models")
    data class GetAvailableModels(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("set_model")
    data class SetModel(
        val id: String? = null,
        val provider: String,
        val modelId: String,
    ) : RpcCommand

    @Serializable
    @SerialName("branch")
    data class Branch(
        val id: String? = null,
        val entryId: String,
    ) : RpcCommand
}

fun RpcCommand.toJson(): String = RpcJson.encodeToString(RpcCommand.serializer(), this)

/** One decoded JSON frame from the runtime; unknown fields are ignored. */
@Serializable
data class RpcFrame(
    val type: String,
    val id: String? = null,
    val method: String? = null,
    val title: String? = null,
    val message: JsonElement? = null,
    val targetId: String? = null,
    val timeout: Long? = null,
    val notifyType: String? = null,
    val command: String? = null,
    val success: Boolean? = null,
    val error: String? = null,
    val code: String? = null,
    val data: JsonElement? = null,
    val toolCallId: String? = null,
    val toolName: String? = null,
    val args: JsonElement? = null,
    val partialResult: JsonElement? = null,
    val result: JsonElement? = null,
    val isError: Boolean = false,
    val assistantMessageEvent: JsonElement? = null,
    val messages: JsonElement? = null,
)

object RpcFrameTypes {
    const val READY = "ready"
    const val RESPONSE = "response"
    const val MESSAGE_START = "message_start"
    const val MESSAGE_UPDATE = "message_update"
    const val MESSAGE_END = "message_end"
    const val AGENT_END = "agent_end"
    const val TOOL_START = "tool_execution_start"
    const val TOOL_UPDATE = "tool_execution_update"
    const val TOOL_END = "tool_execution_end"
    const val EXTENSION_UI_REQUEST = "extension_ui_request"
    const val EXTENSION_UI_CANCEL = "cancel"
}

@Serializable
data class AssistantDelta(
    val type: String,
    val delta: String? = null,
)

fun RpcFrame.delta(): AssistantDelta? = assistantMessageEvent?.let { element ->
    runCatching { RpcJson.decodeFromJsonElement(AssistantDelta.serializer(), element) }.getOrNull()
}

/** Dialog frame payload; `cancel`/`notify` are handled as notices, not dialogs. */
@Serializable
data class ExtensionUiRequest(
    val id: String,
    val method: String,
    val title: String? = null,
    val message: String? = null,
    val options: List<String> = emptyList(),
    val placeholder: String? = null,
    val timeout: Long? = null,
    val targetId: String? = null,
    val notifyType: String? = null,
)

@Serializable
data class ExtensionUiResponse(
    val id: String,
    val value: String? = null,
    val confirmed: Boolean? = null,
    val cancelled: Boolean = false,
    @SerialName("timed_out") val timedOut: Boolean? = null,
)

fun ExtensionUiResponse.toWireJson(): String = buildJsonObject {
    put("type", "extension_ui_response")
    put("id", id)
    value?.let { put("value", it) }
    confirmed?.let { put("confirmed", it) }
    if (cancelled) put("cancelled", true)
    timedOut?.let { put("timed_out", it) }
}.toString()

fun JsonElement.textContent(): String = when (this) {
    is JsonPrimitive -> if (isString) content else ""
    is JsonObject -> this["text"]?.jsonPrimitive?.contentOrNull.orEmpty()
    is JsonArray -> joinToString(separator = "") { block ->
        val objectBlock = block as? JsonObject ?: return@joinToString ""
        val kind = objectBlock["type"]?.jsonPrimitive?.contentOrNull
        if (kind == "text" || kind == null) {
            objectBlock["text"]?.jsonPrimitive?.contentOrNull.orEmpty()
        } else {
            ""
        }
    }
}

fun JsonElement.thinkingContent(): String = when (this) {
    is JsonArray -> joinToString(separator = "") { block ->
        val objectBlock = block as? JsonObject ?: return@joinToString ""
        val kind = objectBlock["type"]?.jsonPrimitive?.contentOrNull
        if (kind == "thinking" || kind == "reasoning") {
            objectBlock["thinking"]?.jsonPrimitive?.contentOrNull
                ?: objectBlock["text"]?.jsonPrimitive?.contentOrNull.orEmpty()
        } else {
            ""
        }
    }
    else -> ""
}

fun JsonElement.messageRole(): String? = (this as? JsonObject)
    ?.get("role")?.jsonPrimitive?.contentOrNull

/** True for a native `{"ok":false,...}` result envelope. */
fun JsonElement.isErrorEnvelope(): Boolean = this is JsonObject &&
    this["ok"]?.jsonPrimitive?.booleanOrNull == false

fun JsonElement.envelopeError(): String? = (this as? JsonObject)
    ?.get("error")?.jsonPrimitive?.contentOrNull
