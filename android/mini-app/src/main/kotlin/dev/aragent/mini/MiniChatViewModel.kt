package dev.aragent.mini

import android.content.Context
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject

data class UiMessage(
    val id: String,
    val role: String,
    val text: String,
)

data class UiApproval(
    val requestId: String,
    val tool: String,
    val summary: String,
    val callId: String = "",
)

data class MiniChatUiState(
    val connecting: Boolean = true,
    val connected: Boolean = false,
    val sessionId: String? = null,
    val models: List<String> = emptyList(),
    val model: String = "",
    val messages: List<UiMessage> = emptyList(),
    val input: String = "",
    val running: Boolean = false,
    val approval: UiApproval? = null,
    val error: String? = null,
    val status: String = "starting",
)

class MiniChatViewModel(
    private val runtime: MiniAgentRuntime,
) : ViewModel() {
    private val _state = MutableStateFlow(MiniChatUiState())
    val state: StateFlow<MiniChatUiState> = _state.asStateFlow()

    private val runtimeScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var pollJob: Job? = null
    private var currentAssistantMessageId: String? = null

    init {
        viewModelScope.launch { start() }
    }

    fun setForeground(active: Boolean) {
        if (!active) {
            _state.update { it.copy(approval = null) }
        }
        viewModelScope.launch { runtime.setForeground(active) }
    }

    fun disconnect() {
        pollJob?.cancel()
        pollJob = null
        runtimeScope.launch { runtime.close() }
    }

    override fun onCleared() {
        pollJob?.cancel()
        pollJob = null
        runtimeScope.launch { runtime.close() }
        super.onCleared()
    }

    fun updateInput(text: String) {
        _state.update { it.copy(input = text) }
    }

    fun dismissError() {
        _state.update { it.copy(error = null) }
    }

    fun selectModel(model: String) {
        _state.update { it.copy(model = model.trim()) }
    }

    fun newSession() {
        if (_state.value.running) return
        viewModelScope.launch {
            createSession()
        }
    }

    fun sendMessage() {
        val snapshot = _state.value
        if (snapshot.running || !snapshot.connected) return
        val sessionId = snapshot.sessionId ?: return
        val text = snapshot.input.trim()
        if (text.isEmpty()) return
        if (snapshot.model.isBlank()) {
            _state.update { it.copy(error = "select or enter a model id first") }
            return
        }
        val promptId = UUID.randomUUID().toString()
        _state.update { state ->
            state.copy(
                input = "",
                running = true,
                approval = null,
                error = null,
                status = "thinking",
                messages = state.messages + UiMessage(
                    id = "user-$promptId",
                    role = "user",
                    text = text,
                ),
            )
        }
        viewModelScope.launch {
            val response = sendRequest(
                "turn.prompt",
                buildJsonObject {
                    put("session_id", sessionId)
                    put("prompt_id", promptId)
                    put("text", text)
                    put("model", snapshot.model)
                },
            )
            if (response["ok"]?.jsonPrimitive?.booleanOrNull != true) {
                _state.update {
                    it.copy(running = false, error = responseError(response))
                }
            }
        }
    }

    fun cancelTurn() {
        val sessionId = _state.value.sessionId ?: return
        viewModelScope.launch {
            sendRequest(
                "turn.cancel",
                buildJsonObject { put("session_id", sessionId) },
            )
        }
    }

    fun respondApproval(allow: Boolean) {
        val approval = _state.value.approval ?: return
        _state.update { it.copy(approval = null) }
        viewModelScope.launch {
            val response = sendRequest(
                "approval.respond",
                buildJsonObject {
                    put("request_id", approval.requestId)
                    put("allow", allow)
                },
            )
            if (response["ok"]?.jsonPrimitive?.booleanOrNull != true) {
                val code = response["error"]?.jsonObject
                    ?.get("code")
                    ?.jsonPrimitive
                    ?.contentOrNull
                if (code == "NotFound") {
                    _state.update { state ->
                        if (state.approval?.requestId == approval.requestId) {
                            state.copy(approval = null)
                        } else {
                            state
                        }
                    }
                } else {
                    _state.update { it.copy(error = responseError(response)) }
                }
            }
        }
    }

    private suspend fun start() {
        _state.update { it.copy(connecting = true, status = "connecting", error = null) }
        val connected = runtime.connect()
        if (connected.isFailure) {
            _state.update {
                it.copy(
                    connecting = false,
                    status = "error",
                    error = connected.exceptionOrNull()?.message ?: "connection failed",
                )
            }
            return
        }
        val models = fetchModels()
        _state.update {
            it.copy(
                connected = true,
                connecting = false,
                models = models,
                status = "ready",
                error = if (models.isEmpty()) "router returned no models" else it.error,
            )
        }
        createSession()
        startPolling()
    }

    private suspend fun fetchModels(): List<String> {
        val response = sendRequest("models.list", buildJsonObject {})
        if (response["ok"]?.jsonPrimitive?.booleanOrNull != true) {
            _state.update { it.copy(error = responseError(response)) }
            return emptyList()
        }
        return runCatching {
            response["result"]?.jsonObject
                ?.get("models")
                ?.jsonArray
                ?.mapNotNull { element ->
                    element.jsonObject["id"]?.jsonPrimitive?.contentOrNull
                }
                .orEmpty()
        }.getOrDefault(emptyList())
    }

    private suspend fun createSession() {
        val response = sendRequest("session.create", buildJsonObject {})
        if (response["ok"]?.jsonPrimitive?.booleanOrNull != true) {
            _state.update { it.copy(error = responseError(response)) }
            return
        }
        val sessionId = runCatching {
            response["result"]?.jsonObject
                ?.get("session")
                ?.jsonObject
                ?.get("header")
                ?.jsonObject
                ?.get("session_id")
                ?.jsonPrimitive
                ?.contentOrNull
        }.getOrNull()
        if (sessionId.isNullOrBlank()) {
            _state.update { it.copy(error = "session.create returned no session id") }
            return
        }
        currentAssistantMessageId = null
        _state.update {
            it.copy(
                sessionId = sessionId,
                messages = emptyList(),
                approval = null,
                running = false,
                error = null,
                status = "ready",
            )
        }
    }

    private fun startPolling() {
        pollJob?.cancel()
        pollJob = viewModelScope.launch {
            while (isActive) {
                if (runtime.disconnected.value) {
                    handleDisconnected()
                    break
                }
                val events = runtime.drainEvents()
                events.forEach(::handleEvent)
                if (runtime.disconnected.value) {
                    handleDisconnected()
                    break
                }
                delay(POLL_INTERVAL_MS)
            }
        }
    }

    private fun handleDisconnected() {
        _state.update {
            it.copy(
                connected = false,
                connecting = false,
                running = false,
                approval = null,
                status = "disconnected",
                error = "server connection lost",
            )
        }
    }

    private fun handleEvent(raw: String) {
        val event = runCatching { Json.parseToJsonElement(raw).jsonObject }.getOrNull() ?: return
        when (event["type"]?.jsonPrimitive?.contentOrNull) {
            "turn.started" -> {
                _state.update { it.copy(running = true, status = "thinking", error = null) }
            },
            "assistant.delta" -> {
                val delta = event["text"]?.jsonPrimitive?.contentOrNull.orEmpty()
                if (delta.isNotEmpty()) {
                    val messageId = currentAssistantMessageId ?: UUID.randomUUID().toString().also {
                        currentAssistantMessageId = it
                        _state.update { state ->
                            state.copy(messages = state.messages + UiMessage(it, "assistant", ""))
                        }
                    }
                    _state.update { state ->
                        state.copy(
                            messages = state.messages.map { message ->
                                if (message.id == messageId) message.copy(text = message.text + delta)
                                else message
                            },
                        )
                    }
                }
            },
            "assistant.message" -> {
                val text = event["text"]?.jsonPrimitive?.contentOrNull.orEmpty()
                val messageId = currentAssistantMessageId
                if (messageId != null) {
                    _state.update { state ->
                        state.copy(
                            messages = state.messages.map { message ->
                                if (message.id == messageId) message.copy(text = text) else message
                            },
                        )
                    }
                } else if (text.isNotEmpty()) {
                    _state.update { state ->
                        state.copy(
                            messages = state.messages + UiMessage(
                                UUID.randomUUID().toString(),
                                "assistant",
                                text,
                            ),
                        )
                    }
                }
                currentAssistantMessageId = null
            },
            "tool.started" -> {
                val callId = event["call_id"]?.jsonPrimitive?.contentOrNull ?: return
                val name = event["name"]?.jsonPrimitive?.contentOrNull ?: "tool"
                upsertToolMessage(callId, "running: $name")
            },
            "tool.result" -> {
                val callId = event["call_id"]?.jsonPrimitive?.contentOrNull ?: return
                val ok = event["ok"]?.jsonPrimitive?.booleanOrNull == true
                val content = event["content"]?.jsonPrimitive?.contentOrNull
                val error = event["error"]?.jsonObject
                val text = if (ok) {
                    content.orEmpty().ifBlank { "ok" }
                } else {
                    val code = error?.get("code")?.jsonPrimitive?.contentOrNull
                    val message = error?.get("message")?.jsonPrimitive?.contentOrNull
                    listOfNotNull(code, message, content).joinToString(": ").ifBlank { "tool failed" }
                }
                upsertToolMessage(callId, text)
                if (callId.isNotEmpty()) {
                    _state.update { state ->
                        if (state.approval?.callId == callId) state.copy(approval = null) else state
                    }
                }
            },
            "approval.requested" -> {
                val requestId = event["request_id"]?.jsonPrimitive?.contentOrNull ?: return
                val callId = event["call_id"]?.jsonPrimitive?.contentOrNull.orEmpty()
                val tool = event["tool"]?.jsonPrimitive?.contentOrNull ?: "tool"
                val summary = event["summary"]?.jsonPrimitive?.contentOrNull ?: ""
                _state.update {
                    it.copy(approval = UiApproval(requestId, tool, summary, callId))
                }
            },
            "turn.finished" -> {
                val status = event["status"]?.jsonPrimitive?.contentOrNull ?: "completed"
                val error = event["error"]?.jsonObject
                val message = if (error != null) {
                    val code = error["code"]?.jsonPrimitive?.contentOrNull
                    val text = error["message"]?.jsonPrimitive?.contentOrNull
                    listOfNotNull(code, text).joinToString(": ")
                } else {
                    null
                }
                val reason = event["reason"]?.jsonPrimitive?.contentOrNull
                currentAssistantMessageId = null
                _state.update { state ->
                    val nextMessages = if (message != null) {
                        state.messages + UiMessage(UUID.randomUUID().toString(), "status", message)
                    } else if (status == "cancelled") {
                        state.messages + UiMessage(UUID.randomUUID().toString(), "status", reason ?: "cancelled")
                    } else {
                        state.messages
                    }
                    state.copy(
                        running = false,
                        status = status,
                        approval = null,
                        messages = nextMessages,
                    )
                }
            },
        }
    }

    private fun upsertToolMessage(callId: String, text: String) {
        _state.update { state ->
            val id = "tool-$callId"
            val exists = state.messages.any { it.id == id }
            val messages = if (exists) {
                state.messages.map { message ->
                    if (message.id == id) message.copy(text = text) else message
                }
            } else {
                state.messages + UiMessage(id, "tool", text)
            }
            state.copy(messages = messages)
        }
    }

    private suspend fun sendRequest(method: String, params: JsonObject): JsonObject {
        val id = UUID.randomUUID().toString()
        val raw = buildJsonObject {
            put("v", 1)
            put("id", id)
            put("method", method)
            put("params", params)
        }.toString()
        val response = runtime.request(raw)
        return runCatching { Json.parseToJsonElement(response).jsonObject }.getOrElse {
            buildJsonObject {
                put("ok", false)
                putJsonObject("error") {
                    put("code", "Internal")
                    put("message", "invalid runtime response")
                }
            }
        }
    }

    private fun responseError(response: JsonObject): String {
        val error = response["error"]?.jsonObject ?: return "request failed"
        val code = error["code"]?.jsonPrimitive?.contentOrNull
        val message = error["message"]?.jsonPrimitive?.contentOrNull
        return listOfNotNull(code, message).joinToString(": ").ifBlank { "request failed" }
    }

    companion object {
        private const val POLL_INTERVAL_MS = 120L

        fun factory(context: Context): ViewModelProvider.Factory =
            object : ViewModelProvider.Factory {
                @Suppress("UNCHECKED_CAST")
                override fun <T : ViewModel> create(modelClass: Class<T>): T {
                    return MiniChatViewModel(AndroidMiniAgentRuntime(context)) as T
                }
            }
    }
}
