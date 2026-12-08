package dev.aragent.feature.chat

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.rpc.AgentRepository
import dev.aragent.core.data.rpc.ExtensionUiRequest
import dev.aragent.core.data.rpc.ExtensionUiResponse
import dev.aragent.core.data.rpc.RpcCommand
import dev.aragent.core.data.rpc.RpcFrame
import dev.aragent.core.data.rpc.RpcFrameTypes
import dev.aragent.core.data.rpc.delta
import dev.aragent.core.data.rpc.textContent
import dev.aragent.core.data.rpc.thinkingContent
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive

class ChatViewModel(private val repository: AgentRepository) : ViewModel() {

    private val _state = MutableStateFlow(ChatUiState())
    val state: StateFlow<ChatUiState> = _state.asStateFlow()

    private var localEchoSeq = 0
    private var dialogTimeoutJob: Job? = null
    private var autoModelRequested = false
    private var runtimeHasModel = false

    init {
        viewModelScope.launch { repository.frames.collect(::handleFrame) }
        viewModelScope.launch {
            repository.dialogs.collect { request ->
                showDialog(request)
            }
        }
        refresh()
    }

    fun refresh() {
        viewModelScope.launch {
            repository.messages()
                .onSuccess(::applyMessageSnapshot)
                .onFailure(::fail)
            repository.state()
                .onSuccess(::applyStateSnapshot)
                .onFailure(::fail)
        }
    }

    fun sendPrompt(text: String) {
        val message = text.trim()
        if (message.isEmpty()) return
        AragentLog.i(AragentLog.TAG_UI, "ChatViewModel.sendPrompt chars=${message.length}")
        _state.update { current ->
            current.copy(
                timeline = current.timeline + ChatTimelineItem.Message(
                    ChatMessage(
                        id = "local-${localEchoSeq++}",
                        role = "user",
                        text = message,
                    ),
                ),
                streaming = true,
                error = null,
            )
        }
        viewModelScope.launch {
            repository.send(RpcCommand.Prompt(message = message)).onFailure(::fail)
        }
    }

    fun steer(text: String) {
        val message = text.trim()
        if (message.isEmpty()) return
        viewModelScope.launch {
            repository.send(RpcCommand.Steer(message = message)).onFailure(::fail)
        }
    }

    fun followUp(text: String) {
        val message = text.trim()
        if (message.isEmpty()) return
        viewModelScope.launch {
            repository.send(RpcCommand.FollowUp(message = message)).onFailure(::fail)
        }
    }

    fun selectModel(provider: String, modelId: String) {
        if (provider.isBlank() || modelId.isBlank()) return
        AragentLog.i(AragentLog.TAG_UI, "ChatViewModel.selectModel $provider/$modelId")
        viewModelScope.launch {
            repository.send(RpcCommand.SetModel(provider = provider, modelId = modelId))
                .onSuccess {
                    runtimeHasModel = true
                    _state.update {
                        it.copy(
                            currentModel = "$provider/$modelId",
                            notice = "Model set to $provider/$modelId",
                            error = null,
                        )
                    }
                    refresh()
                }
                .onFailure(::fail)
        }
    }

    fun loadModels() {
        viewModelScope.launch {
            repository.send(RpcCommand.GetAvailableModels()).onFailure(::fail)
        }
    }

    fun abort() {
        AragentLog.i(AragentLog.TAG_UI, "ChatViewModel.abort")
        viewModelScope.launch {
            repository.cancelTurn().onFailure(::fail)
        }
    }

    fun answerDialog(confirmed: Boolean) {
        val dialog = _state.value.dialog ?: return
        AragentLog.i(AragentLog.TAG_UI, "ChatViewModel.answerDialog id=${dialog.id} confirmed=$confirmed")
        clearDialog()
        viewModelScope.launch {
            repository.respondToDialog(ExtensionUiResponse(id = dialog.id, confirmed = confirmed))
                .onFailure(::fail)
        }
    }

    fun answerDialogValue(value: String) {
        val dialog = _state.value.dialog ?: return
        AragentLog.i(AragentLog.TAG_UI, "ChatViewModel.answerDialogValue id=${dialog.id}")
        clearDialog()
        viewModelScope.launch {
            repository.respondToDialog(ExtensionUiResponse(id = dialog.id, value = value))
                .onFailure(::fail)
        }
    }

    fun cancelDialog() {
        val dialog = _state.value.dialog ?: return
        AragentLog.i(AragentLog.TAG_UI, "ChatViewModel.cancelDialog id=${dialog.id}")
        clearDialog()
        viewModelScope.launch {
            repository.respondToDialog(ExtensionUiResponse(id = dialog.id, cancelled = true))
                .onFailure(::fail)
        }
    }

    fun dismissError() {
        _state.update { it.copy(error = null) }
    }

    fun dismissNotice() {
        _state.update { it.copy(notice = null) }
    }

    private fun handleFrame(frame: RpcFrame) {
        when (frame.type) {
            RpcFrameTypes.READY -> {
                autoModelRequested = false
                _state.update { it.copy(ready = true, error = null) }
                refresh()
                viewModelScope.launch {
                    repository.send(RpcCommand.GetAvailableModels())
                }
            }
            RpcFrameTypes.RESPONSE -> {
                if (frame.success == false) {
                    failMessage(frame.error ?: "command failed")
                } else if (frame.command == "get_available_models") {
                    applyAvailableModels(frame.data)
                    selectDefaultModel(frame.data)
                }
            }
            RpcFrameTypes.MESSAGE_START -> frame.message?.let { upsertMessage(it, streaming = true) }
            RpcFrameTypes.MESSAGE_UPDATE -> handleMessageUpdate(frame)
            RpcFrameTypes.MESSAGE_END -> frame.message?.let { upsertMessage(it, streaming = false) }
            RpcFrameTypes.AGENT_END -> _state.update { it.copy(streaming = false) }
            RpcFrameTypes.TOOL_START -> startTool(frame)
            RpcFrameTypes.TOOL_UPDATE -> updateTool(frame)
            RpcFrameTypes.TOOL_END -> endTool(frame)
            RpcFrameTypes.EXTENSION_UI_REQUEST -> handleUiFrame(frame)
        }
    }

    private fun applyAvailableModels(data: JsonElement?) {
        val models = parseModelOptions(data)
        if (models.isNotEmpty()) {
            _state.update { it.copy(availableModels = models) }
        }
    }

    /** Uses the first advertised model when the runtime started without one. */
    private fun selectDefaultModel(data: JsonElement?) {
        if (autoModelRequested || runtimeHasModel) return
        val first = parseModelOptions(data).firstOrNull() ?: return
        autoModelRequested = true
        viewModelScope.launch {
            repository.send(RpcCommand.SetModel(provider = first.provider, modelId = first.modelId))
                .onSuccess {
                    runtimeHasModel = true
                    _state.update { it.copy(currentModel = first.label) }
                }
                .onFailure { error ->
                    autoModelRequested = false
                    fail(error)
                }
        }
    }

    private fun parseModelOptions(data: JsonElement?): List<ChatModelOption> {
        val array = when (data) {
            is JsonArray -> data
            is JsonObject -> data["models"] as? JsonArray
            else -> null
        } ?: return emptyList()
        return array.mapNotNull { item ->
            val obj = item as? JsonObject ?: return@mapNotNull null
            val provider = obj["provider"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null
            val id = obj["id"]?.jsonPrimitive?.contentOrNull
                ?: obj["modelId"]?.jsonPrimitive?.contentOrNull
                ?: return@mapNotNull null
            ChatModelOption(provider = provider, modelId = id)
        }
    }

    private fun handleUiFrame(frame: RpcFrame) {
        when (frame.method) {
            RpcFrameTypes.EXTENSION_UI_CANCEL -> {
                if (frame.targetId != null && _state.value.dialog?.id == frame.targetId) {
                    clearDialog()
                }
            }
            "notify" -> {
                val text = when (val message = frame.message) {
                    is JsonPrimitive -> message.contentOrNull
                    null -> null
                    else -> message.toString()
                }
                if (!text.isNullOrBlank()) {
                    _state.update { it.copy(notice = text) }
                }
            }
        }
    }

    private fun showDialog(request: ExtensionUiRequest) {
        clearDialog()
        _state.update { it.copy(dialog = request) }
        val timeout = request.timeout ?: return
        if (timeout <= 0) return
        dialogTimeoutJob = viewModelScope.launch {
            delay(timeout)
            if (_state.value.dialog?.id == request.id) {
                clearDialog()
            }
        }
    }

    private fun clearDialog() {
        dialogTimeoutJob?.cancel()
        dialogTimeoutJob = null
        _state.update { it.copy(dialog = null) }
    }

    private fun handleMessageUpdate(frame: RpcFrame) {
        val event = frame.delta() ?: return
        val text = event.delta ?: return
        when (event.type) {
            "text_delta" -> appendDelta(text, thinking = false)
            "thinking_delta" -> appendDelta(text, thinking = true)
        }
    }

    private fun appendDelta(text: String, thinking: Boolean) {
        _state.update { current ->
            val timeline = current.timeline.toMutableList()
            val index = timeline.indexOfLast { it is ChatTimelineItem.Message && it.message.streaming }
            if (index >= 0) {
                val existing = (timeline[index] as ChatTimelineItem.Message).message
                val updated = if (thinking) {
                    existing.copy(thinking = existing.thinking + text)
                } else {
                    existing.copy(text = existing.text + text)
                }
                timeline[index] = ChatTimelineItem.Message(updated)
            } else {
                timeline += ChatTimelineItem.Message(
                    ChatMessage(
                        id = "streaming-assistant-${timeline.size}",
                        role = "assistant",
                        text = if (thinking) "" else text,
                        thinking = if (thinking) text else "",
                        streaming = true,
                    ),
                )
            }
            current.copy(timeline = timeline, streaming = true)
        }
    }

    private fun upsertMessage(element: JsonElement, streaming: Boolean) {
        val parsed = toMessageWithTools(element) ?: return
        if (parsed.role == "toolResult") {
            applyToolResultMessage(element)
            return
        }
        _state.update { current ->
            val timeline = current.timeline.toMutableList()
            if (parsed.role == "user") {
                val echo = timeline.indexOfLast {
                    it is ChatTimelineItem.Message &&
                        it.message.role == "user" &&
                        it.message.id.startsWith("local-") &&
                        it.message.text == parsed.text
                }
                if (echo >= 0) timeline.removeAt(echo)
            }
            val message = ChatMessage(
                id = parsed.id,
                role = parsed.role,
                text = parsed.text,
                thinking = parsed.thinking,
                streaming = streaming,
            )
            val streamingIndex = timeline.indexOfLast {
                it is ChatTimelineItem.Message && it.message.streaming
            }
            val shouldRenderMessage = message.text.isNotEmpty() || message.thinking.isNotEmpty() || streaming
            when {
                streamingIndex >= 0 && message.role == "assistant" -> {
                    if (shouldRenderMessage) {
                        timeline[streamingIndex] = ChatTimelineItem.Message(message)
                    } else {
                        timeline.removeAt(streamingIndex)
                    }
                }
                shouldRenderMessage -> {
                    val existing = timeline.indexOfFirst {
                        it is ChatTimelineItem.Message && it.message.id == message.id
                    }
                    if (existing >= 0) {
                        timeline[existing] = ChatTimelineItem.Message(message)
                    } else {
                        timeline += ChatTimelineItem.Message(message)
                    }
                }
            }
            current.copy(
                timeline = timeline,
                streaming = streaming && message.role == "assistant",
            )
        }
    }

    private fun applyToolResultMessage(element: JsonElement) {
        val obj = element as? JsonObject ?: return
        val callId = obj["toolCallId"]?.jsonPrimitive?.contentOrNull ?: return
        val output = obj["content"]?.textContent().orEmpty()
        val isError = obj["isError"]?.jsonPrimitive?.booleanOrNull ?: false
        _state.update { current ->
            current.copy(
                timeline = current.timeline.map { item ->
                    if (item is ChatTimelineItem.Tool && item.tool.id == callId) {
                        ChatTimelineItem.Tool(
                            item.tool.copy(output = output, running = false, isError = isError),
                        )
                    } else {
                        item
                    }
                },
            )
        }
    }

    private fun startTool(frame: RpcFrame) {
        val id = frame.toolCallId ?: return
        val name = frame.toolName ?: "tool"
        val argsRaw = frame.args?.toString().orEmpty()
        val tool = ToolRun(
            id = id,
            name = name,
            args = argsRaw,
            argsSummary = summarizeToolArgs(name, frame.args),
        )
        _state.update { current ->
            val timeline = current.timeline.toMutableList()
            val existing = timeline.indexOfFirst { it is ChatTimelineItem.Tool && it.tool.id == id }
            if (existing >= 0) {
                timeline[existing] = ChatTimelineItem.Tool(tool)
            } else {
                timeline += ChatTimelineItem.Tool(tool)
            }
            current.copy(timeline = timeline)
        }
    }

    private fun updateTool(frame: RpcFrame) {
        val id = frame.toolCallId ?: return
        val output = (frame.partialResult as? JsonObject)?.get("content")?.textContent()
            ?: frame.partialResult?.toString()
            ?: return
        _state.update { current ->
            current.copy(
                timeline = current.timeline.map { item ->
                    if (item is ChatTimelineItem.Tool && item.tool.id == id) {
                        ChatTimelineItem.Tool(item.tool.copy(output = output))
                    } else {
                        item
                    }
                },
            )
        }
    }

    private fun endTool(frame: RpcFrame) {
        val id = frame.toolCallId ?: return
        val result = frame.result
        val output = (result as? JsonObject)?.get("content")?.textContent()
            ?: result?.toString().orEmpty()
        _state.update { current ->
            current.copy(
                timeline = current.timeline.map { item ->
                    if (item is ChatTimelineItem.Tool && item.tool.id == id) {
                        ChatTimelineItem.Tool(
                            item.tool.copy(output = output, running = false, isError = frame.isError),
                        )
                    } else {
                        item
                    }
                },
            )
        }
    }

    private fun applyMessageSnapshot(element: JsonElement) {
        val array = when (element) {
            is JsonArray -> element
            is JsonObject -> element["messages"] as? JsonArray
                ?: ((element["data"] as? JsonObject)?.get("messages") as? JsonArray)
            else -> null
        } ?: return

        val rebuilt = mutableListOf<ChatTimelineItem>()
        for (raw in array) {
            val obj = raw as? JsonObject ?: continue
            val role = obj["role"]?.jsonPrimitive?.contentOrNull ?: continue
            if (role == "toolResult") {
                val callId = obj["toolCallId"]?.jsonPrimitive?.contentOrNull ?: continue
                val output = obj["content"]?.textContent().orEmpty()
                val isError = obj["isError"]?.jsonPrimitive?.booleanOrNull ?: false
                val idx = rebuilt.indexOfLast { it is ChatTimelineItem.Tool && it.tool.id == callId }
                if (idx >= 0) {
                    val existing = (rebuilt[idx] as ChatTimelineItem.Tool).tool
                    rebuilt[idx] = ChatTimelineItem.Tool(
                        existing.copy(output = output, running = false, isError = isError),
                    )
                }
                continue
            }
            val parsed = toMessageWithTools(obj) ?: continue
            if (parsed.text.isNotEmpty() || parsed.thinking.isNotEmpty()) {
                rebuilt += ChatTimelineItem.Message(
                    ChatMessage(
                        id = parsed.id,
                        role = parsed.role,
                        text = parsed.text,
                        thinking = parsed.thinking,
                    ),
                )
            }
            for (tool in parsed.toolCalls) {
                rebuilt += ChatTimelineItem.Tool(tool)
            }
        }
        _state.update { it.copy(timeline = rebuilt) }
    }

    private fun applyStateSnapshot(element: JsonElement) {
        val objectValue = element as? JsonObject ?: return
        val modelObj = objectValue["model"] as? JsonObject
        runtimeHasModel = modelObj != null
        val modelLabel = modelObj?.let {
            val provider = it["provider"]?.jsonPrimitive?.contentOrNull
            val id = it["id"]?.jsonPrimitive?.contentOrNull
                ?: it["modelId"]?.jsonPrimitive?.contentOrNull
            if (provider != null && id != null) "$provider/$id" else null
        }
        val thinkingLevel = objectValue["thinkingLevel"]?.jsonPrimitive?.contentOrNull
        val streaming = objectValue["isStreaming"]?.jsonPrimitive?.booleanOrNull ?: false
        _state.update {
            it.copy(
                streaming = streaming,
                currentModel = modelLabel ?: it.currentModel,
                thinkingLevel = thinkingLevel ?: it.thinkingLevel,
            )
        }
    }

    private data class ParsedMessage(
        val id: String,
        val role: String,
        val text: String,
        val thinking: String,
        val toolCalls: List<ToolRun>,
    )

    private fun toMessageWithTools(element: JsonElement): ParsedMessage? {
        val objectValue = element as? JsonObject ?: return null
        val role = objectValue["role"]?.jsonPrimitive?.contentOrNull ?: return null
        val content = objectValue["content"]
        val text = content?.textContent().orEmpty()
        val thinking = content?.thinkingContent().orEmpty()
        val timestamp = objectValue["timestamp"]?.jsonPrimitive?.contentOrNull
        val id = objectValue["id"]?.jsonPrimitive?.contentOrNull
            ?: "message-$role-${timestamp ?: (text + thinking).hashCode()}"
        val toolCalls = (content as? JsonArray)?.mapNotNull { block ->
            val blockObj = block as? JsonObject ?: return@mapNotNull null
            if (blockObj["type"]?.jsonPrimitive?.contentOrNull != "toolCall") return@mapNotNull null
            val callId = blockObj["id"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null
            val name = blockObj["name"]?.jsonPrimitive?.contentOrNull ?: "tool"
            val argsElem = blockObj["arguments"]
            ToolRun(
                id = callId,
                name = name,
                args = argsElem?.toString().orEmpty(),
                argsSummary = summarizeToolArgs(name, argsElem),
                running = false,
            )
        }.orEmpty()
        return ParsedMessage(id = id, role = role, text = text, thinking = thinking, toolCalls = toolCalls)
    }

    private fun summarizeToolArgs(toolName: String, args: JsonElement?): String {
        val obj = args as? JsonObject ?: return args?.toString()?.take(64).orEmpty()
        val preferredKeys = when (toolName.lowercase()) {
            "read", "write", "edit" -> listOf("path", "file", "filePath")
            "bash", "shell" -> listOf("command", "cmd")
            "grep", "glob" -> listOf("pattern", "path", "query")
            "eval" -> listOf("language", "title")
            "web_search" -> listOf("query")
            "web_fetch" -> listOf("url")
            else -> listOf("path", "command", "pattern", "query", "title", "url")
        }
        for (key in preferredKeys) {
            val value = (obj[key] as? JsonPrimitive)?.contentOrNull?.trim()
            if (!value.isNullOrEmpty()) {
                return value.lineSequence().firstOrNull().orEmpty().take(72)
            }
        }
        return obj.entries.firstOrNull()?.let { (k, v) ->
            val str = (v as? JsonPrimitive)?.contentOrNull ?: v.toString()
            "$k: ${str.lineSequence().firstOrNull().orEmpty().take(56)}"
        }.orEmpty()
    }

    private fun fail(error: Throwable) {
        AragentLog.w(AragentLog.TAG_UI, "ChatViewModel error", error)
        _state.update { it.copy(error = error.message ?: error::class.simpleName ?: "agent error") }
    }

    private fun failMessage(message: String) {
        AragentLog.w(AragentLog.TAG_UI, "ChatViewModel error: $message")
        _state.update {
            it.copy(
                streaming = false,
                error = message,
            )
        }
    }
}
