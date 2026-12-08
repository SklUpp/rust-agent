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
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay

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
                messages = current.messages + ChatMessage(
                    id = "local-${localEchoSeq++}",
                    role = "user",
                    text = message,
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

    /** Uses the first advertised model when the runtime started without one. */
    private fun selectDefaultModel(data: JsonElement?) {
        if (autoModelRequested || runtimeHasModel) return
        val models = when (val payload = data) {
            is JsonArray -> payload
            is JsonObject -> payload["models"] as? JsonArray
            else -> null
        } ?: return
        val first = models.firstOrNull() as? JsonObject ?: return
        val provider = first["provider"]?.jsonPrimitive?.contentOrNull ?: return
        val modelId = first["id"]?.jsonPrimitive?.contentOrNull
            ?: first["modelId"]?.jsonPrimitive?.contentOrNull
            ?: return
        autoModelRequested = true
        viewModelScope.launch {
            repository.send(RpcCommand.SetModel(provider = provider, modelId = modelId))
                .onFailure { error ->
                    autoModelRequested = false
                    fail(error)
                }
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
            val messages = current.messages.toMutableList()
            val index = messages.indexOfLast { it.streaming }
            if (index >= 0) {
                val existing = messages[index]
                messages[index] = if (thinking) {
                    existing.copy(thinking = existing.thinking + text)
                } else {
                    existing.copy(text = existing.text + text)
                }
            } else {
                messages += ChatMessage(
                    id = "streaming-assistant",
                    role = "assistant",
                    text = if (thinking) "" else text,
                    thinking = if (thinking) text else "",
                    streaming = true,
                )
            }
            current.copy(messages = messages, streaming = true)
        }
    }

    private fun upsertMessage(element: JsonElement, streaming: Boolean) {
        val message = toMessage(element) ?: return
        _state.update { current ->
            val messages = current.messages.toMutableList()
            if (message.role == "user") {
                val echo = messages.indexOfLast {
                    it.role == "user" && it.id.startsWith("local-") && it.text == message.text
                }
                if (echo >= 0) messages.removeAt(echo)
            }
            val streamingIndex = messages.indexOfLast { it.streaming }
            when {
                streamingIndex >= 0 && message.role == "assistant" ->
                    messages[streamingIndex] = message.copy(streaming = streaming)
                messages.none { it.id == message.id } ->
                    messages += message.copy(streaming = streaming)
                else -> {
                    val existing = messages.indexOfFirst { it.id == message.id }
                    if (existing >= 0) messages[existing] = message.copy(streaming = streaming)
                }
            }
            current.copy(messages = messages, streaming = streaming && message.role == "assistant")
        }
    }

    private fun startTool(frame: RpcFrame) {
        val id = frame.toolCallId ?: return
        val tool = ToolRun(
            id = id,
            name = frame.toolName ?: "tool",
            args = frame.args?.toString().orEmpty(),
        )
        _state.update { current -> current.copy(tools = current.tools + tool) }
    }

    private fun updateTool(frame: RpcFrame) {
        val id = frame.toolCallId ?: return
        val output = frame.partialResult?.toString() ?: return
        _state.update { current ->
            current.copy(
                tools = current.tools.map { tool ->
                    if (tool.id == id) tool.copy(output = output) else tool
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
                tools = current.tools.map { tool ->
                    if (tool.id == id) {
                        tool.copy(output = output, running = false, isError = frame.isError)
                    } else {
                        tool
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
        val messages = array.mapNotNull(::toMessage)
        _state.update { it.copy(messages = messages) }
    }

    private fun applyStateSnapshot(element: JsonElement) {
        val objectValue = element as? JsonObject ?: return
        runtimeHasModel = objectValue["model"] is JsonObject
        val streaming = objectValue["isStreaming"]?.jsonPrimitive?.booleanOrNull ?: false
        _state.update { it.copy(streaming = streaming) }
    }

    private fun toMessage(element: JsonElement): ChatMessage? {
        val objectValue = element as? JsonObject ?: return null
        val role = objectValue["role"]?.jsonPrimitive?.contentOrNull ?: return null
        val content = objectValue["content"]
        val text = content?.textContent().orEmpty()
        val thinking = content?.thinkingContent().orEmpty()
        val timestamp = objectValue["timestamp"]?.jsonPrimitive?.contentOrNull
        val id = objectValue["id"]?.jsonPrimitive?.contentOrNull
            ?: "message-$role-${timestamp ?: text.hashCode()}"
        return ChatMessage(id = id, role = role, text = text, thinking = thinking)
    }

    private fun fail(error: Throwable) {
        AragentLog.w(AragentLog.TAG_UI, "ChatViewModel error", error)
        _state.update { it.copy(error = error.message ?: error::class.simpleName ?: "agent error") }
    }

    private fun failMessage(message: String) {
        AragentLog.w(AragentLog.TAG_UI, "ChatViewModel error: $message")
        _state.update { it.copy(error = message) }
    }
}
