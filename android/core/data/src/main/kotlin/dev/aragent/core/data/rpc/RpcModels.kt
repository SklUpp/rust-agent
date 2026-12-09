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

@Serializable
data class RpcTodoItem(
    val content: String,
    val status: String = "pending",
    val blocker: String? = null,
)

@Serializable
data class RpcTodoPhase(
    val name: String,
    val tasks: List<RpcTodoItem> = emptyList(),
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
    @SerialName("abort_and_prompt")
    data class AbortAndPrompt(
        val id: String? = null,
        val message: String,
        val images: List<RpcImage>? = null,
    ) : RpcCommand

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

    /**
     * Clones a stored session's branch into a new durable session. Unlike
     * [NewSession], the transcript is copied; `sessionPath` defaults to the
     * active session on the native side.
     */
    @Serializable
    @SerialName("fork")
    data class Fork(
        val id: String? = null,
        val sessionPath: String? = null,
        val name: String? = null,
        /** Branch tree entry to fork from; null forks the active branch. */
        val entryId: String? = null,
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

    @Serializable
    @SerialName("set_thinking_level")
    data class SetThinkingLevel(
        val id: String? = null,
        val level: String,
    ) : RpcCommand

    @Serializable
    @SerialName("compact")
    data class Compact(
        val id: String? = null,
        val customInstructions: String? = null,
    ) : RpcCommand

    @Serializable
    @SerialName("set_auto_compaction")
    data class SetAutoCompaction(
        val id: String? = null,
        val enabled: Boolean,
    ) : RpcCommand

    @Serializable
    @SerialName("bash")
    data class Bash(
        val id: String? = null,
        val command: String,
        /** `!!cmd` runs locally without adding the command or its output to the context. */
        val excludeFromContext: Boolean? = null,
    ) : RpcCommand

    @Serializable
    @SerialName("abort_bash")
    data class AbortBash(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("get_session_stats")
    data class GetSessionStats(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("get_available_commands")
    data class GetAvailableCommands(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("set_subagent_subscription")
    data class SetSubagentSubscription(
        val id: String? = null,
        val level: String,
    ) : RpcCommand

    @Serializable
    @SerialName("get_subagents")
    data class GetSubagents(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("set_session_name")
    data class SetSessionName(
        val id: String? = null,
        val name: String,
    ) : RpcCommand

    @Serializable
    @SerialName("export_html")
    data class ExportHtml(
        val id: String? = null,
        val outputPath: String? = null,
    ) : RpcCommand

    @Serializable
    @SerialName("handoff")
    data class Handoff(
        val id: String? = null,
        val customInstructions: String? = null,
    ) : RpcCommand

    @Serializable
    @SerialName("set_fast_mode")
    data class SetFastMode(
        val id: String? = null,
        val enabled: Boolean,
    ) : RpcCommand

    @Serializable
    @SerialName("cycle_model")
    data class CycleModel(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("cycle_thinking_level")
    data class CycleThinkingLevel(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("set_steering_mode")
    data class SetSteeringMode(
        val id: String? = null,
        val mode: String,
    ) : RpcCommand

    @Serializable
    @SerialName("set_follow_up_mode")
    data class SetFollowUpMode(
        val id: String? = null,
        val mode: String,
    ) : RpcCommand

    @Serializable
    @SerialName("set_interrupt_mode")
    data class SetInterruptMode(
        val id: String? = null,
        val mode: String,
    ) : RpcCommand

    @Serializable
    @SerialName("set_auto_retry")
    data class SetAutoRetry(
        val id: String? = null,
        val enabled: Boolean,
    ) : RpcCommand

    @Serializable
    @SerialName("abort_retry")
    data class AbortRetry(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("get_subagent_messages")
    data class GetSubagentMessages(
        val id: String? = null,
        val subagentId: String? = null,
        val sessionFile: String? = null,
        val fromByte: Long? = null,
    ) : RpcCommand

    @Serializable
    @SerialName("get_branch_messages")
    data class GetBranchMessages(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("get_advisor_status")
    data class GetAdvisorStatus(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("get_last_assistant_text")
    data class GetLastAssistantText(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("get_messages_page")
    data class GetMessagesPage(
        val id: String? = null,
        val cursor: String? = null,
        val limit: Int? = null,
    ) : RpcCommand

    @Serializable
    @SerialName("get_login_providers")
    data class GetLoginProviders(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("login")
    data class Login(
        val id: String? = null,
        val providerId: String,
    ) : RpcCommand

    @Serializable
    @SerialName("set_todos")
    data class SetTodos(
        val id: String? = null,
        val phases: List<RpcTodoPhase>,
    ) : RpcCommand

    /** Ephemeral side question answered from the current session context. */
    @Serializable
    @SerialName("btw")
    data class Btw(
        val id: String? = null,
        val question: String,
    ) : RpcCommand

    @Serializable
    @SerialName("get_context_breakdown")
    data class GetContextBreakdown(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("get_queue")
    data class GetQueue(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("remove_queued")
    data class RemoveQueued(
        val id: String? = null,
        val queue: String,
        val index: Int,
    ) : RpcCommand

    /** Branch/entry tree for the `/tree` sheet. */
    @Serializable
    @SerialName("get_session_tree")
    data class GetSessionTree(val id: String? = null) : RpcCommand

    /** Runtime inspector: MCP servers, skills, context files and memory. */
    @Serializable
    @SerialName("get_inspector")
    data class GetInspector(val id: String? = null) : RpcCommand

    @Serializable
    @SerialName("mcp_login")
    data class McpLogin(
        val id: String? = null,
        val serverName: String,
    ) : RpcCommand

    @Serializable
    @SerialName("mcp_logout")
    data class McpLogout(
        val id: String? = null,
        val serverName: String,
    ) : RpcCommand
}
fun RpcCommand.toJson(): String = RpcJson.encodeToString(RpcCommand.serializer(), this)

/**
 * `get_state` payload. Mirrors the native `RpcSessionState` struct, including
 * the pending steering and follow-up queues.
 */
@Serializable
data class RpcSessionState(
    val model: JsonElement? = null,
    val thinkingLevel: String? = null,
    val isStreaming: Boolean = false,
    val isCompacting: Boolean = false,
    val steeringMode: String? = null,
    val followUpMode: String? = null,
    val interruptMode: String? = null,
    val sessionFile: String? = null,
    val sessionId: String? = null,
    val sessionName: String? = null,
    val autoCompactionEnabled: Boolean = false,
    val queuedMessageCount: Int = 0,
    val queuedSteering: List<String> = emptyList(),
    val queuedFollowUp: List<String> = emptyList(),
    val todoPhases: JsonElement? = null,
    val fastModeEnabled: Boolean = false,
    val tokensPerSecond: Double? = null,
    val fastModeActive: Boolean = false,
    val messageCount: Int = 0,
    val systemPrompt: List<String>? = null,
    val dumpTools: JsonElement? = null,
    val contextUsage: JsonElement? = null,
)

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
    val errorMessage: String? = null,
    val finalError: String? = null,
    val cancelled: Boolean? = null,
    val aborted: Boolean? = null,
    val action: String? = null,
    val reason: String? = null,
    val willRetry: Boolean? = null,
    val payload: JsonElement? = null,
    val url: String? = null,
    val launchUrl: String? = null,
    val instructions: String? = null,
    val attempt: Int? = null,
    val maxAttempts: Int? = null,
    val delayMs: Long? = null,
    val customType: String? = null,
    val details: JsonElement? = null,
    val assistantMessageEvent: JsonElement? = null,
    val messages: JsonElement? = null,
)
object RpcFrameTypes {
    const val READY = "ready"
    const val RESPONSE = "response"
    const val MESSAGE_START = "message_start"
    const val MESSAGE_UPDATE = "message_update"
    const val MESSAGE_END = "message_end"
    const val AGENT_START = "agent_start"
    const val AGENT_END = "agent_end"
    const val TOOL_START = "tool_execution_start"
    const val TOOL_UPDATE = "tool_execution_update"
    const val TOOL_END = "tool_execution_end"
    const val EXTENSION_UI_REQUEST = "extension_ui_request"
    const val EXTENSION_UI_CANCEL = "cancel"
    const val AUTO_COMPACTION_START = "auto_compaction_start"
    const val AUTO_COMPACTION_END = "auto_compaction_end"
    const val AUTO_RETRY_START = "auto_retry_start"
    const val AUTO_RETRY_END = "auto_retry_end"
    const val SUBAGENT_LIFECYCLE = "subagent_lifecycle"
    const val SUBAGENT_PROGRESS = "subagent_progress"
    const val SUBAGENT_EVENT = "subagent_event"
    const val SUBAGENT_START = "subagent_start"
    const val SUBAGENT_UPDATE = "subagent_update"
    const val SUBAGENT_END = "subagent_end"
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
    /** Per-option metadata aligned 1:1 with [options]; `{}` entries carry none. */
    val optionDetails: List<JsonElement> = emptyList(),
    val placeholder: String? = null,
    val timeout: Long? = null,
    val targetId: String? = null,
    val prefill: String? = null,
    val default: String? = null,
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
