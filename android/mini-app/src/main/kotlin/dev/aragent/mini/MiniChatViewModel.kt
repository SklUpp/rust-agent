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
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject

data class UiMessage(
    val id: String,
    val role: String,
    val text: String,
)

data class UiSession(
    val id: String,
    val createdAt: Long,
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
    val approvalSubmitting: Boolean = false,
    val sessions: List<UiSession> = emptyList(),
    val sessionsLoading: Boolean = false,
    val sessionsOpen: Boolean = false,
    val sessionBusy: Boolean = false,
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
    private var connectJob: Job? = null
    private var currentAssistantMessageId: String? = null
    private var sessionsRequestGeneration = 0L

    init {
        launchConnect()
    }

    private fun launchConnect() {
        if (connectJob?.isActive == true) return
        connectJob = viewModelScope.launch { start() }
    }

    fun reconnect() {
        val snapshot = _state.value
        if (snapshot.connecting || snapshot.connected) return
        launchConnect()
    }

    fun openSessions() {
        if (_state.value.connecting || _state.value.running || _state.value.sessionBusy) return
        _state.update { it.copy(sessionsOpen = true, sessionsLoading = true) }
        refreshSessions()
    }

    fun closeSessions() {
        _state.update { it.copy(sessionsOpen = false) }
    }

    fun refreshSessions() {
        if (_state.value.connecting) return
        viewModelScope.launch { fetchSessions() }
    }

    fun setForeground(active: Boolean) {
        if (!active) {
            _state.update { it.copy(approval = null, approvalSubmitting = false) }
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
        _state.update { it.copy(model = model) }
    }

    fun newSession() {
        val snapshot = _state.value
        if (snapshot.running || snapshot.connecting || snapshot.sessionBusy) return
        _state.update { it.copy(sessionBusy = true) }
        viewModelScope.launch {
            try {
                createSession()
            } finally {
                _state.update { it.copy(sessionBusy = false) }
            }
        }
    }

    fun openSession(id: String) {
        val snapshot = _state.value
        if (snapshot.running || snapshot.connecting || snapshot.sessionBusy) return
        _state.update { it.copy(sessionBusy = true) }
        viewModelScope.launch {
            try {
                openSessionInternal(id)
            } finally {
                _state.update { it.copy(sessionBusy = false) }
            }
        }
    }

    private suspend fun openSessionInternal(id: String) {
        val response = sendRequest(
            "session.open",
            buildJsonObject { put("session_id", id) },
        )
        if (response["ok"]?.jsonPrimitive?.booleanOrNull != true) {
            _state.update { it.copy(error = responseError(response)) }
            if (responseErrorCode(response) == "NotFound") {
                fetchSessions()
            }
            return
        }
        val session = response["result"]?.jsonObject?.get("session")?.jsonObject
        val headerId = session
            ?.get("header")?.jsonObject
            ?.get("session_id")?.jsonPrimitive?.contentOrNull
        if (session == null || headerId.isNullOrBlank()) {
            _state.update { it.copy(error = "session.open returned no session") }
            return
        }
        val events = runCatching {
            session["events"]?.jsonArray?.mapNotNull { element ->
                runCatching { element.jsonObject }.getOrNull()
            }.orEmpty()
        }.getOrDefault(emptyList())
        val interrupted = runCatching {
            session["interrupted_calls"]?.jsonArray?.mapNotNull { element ->
                element.jsonPrimitive.contentOrNull
            }.orEmpty()
        }.getOrDefault(emptyList())
        val interruptedTurns = runCatching {
            session["interrupted_turns"]?.jsonArray?.mapNotNull { element ->
                element.jsonPrimitive.contentOrNull
            }.orEmpty()
        }.getOrDefault(emptyList())
        val messages = replayMessages(events, interrupted, interruptedTurns)
        currentAssistantMessageId = null
        _state.update {
            it.copy(
                sessionId = headerId,
                messages = messages,
                approval = null,
                approvalSubmitting = false,
                running = false,
                sessionsOpen = false,
                error = null,
                status = "ready",
            )
        }
        fetchSessions()
    }

    fun deleteSession(id: String) {
        val snapshot = _state.value
        if (snapshot.running || snapshot.connecting || snapshot.sessionBusy) return
        _state.update { it.copy(sessionBusy = true) }
        viewModelScope.launch {
            try {
                deleteSessionInternal(id)
            } finally {
                _state.update { it.copy(sessionBusy = false) }
            }
        }
    }

    private suspend fun deleteSessionInternal(id: String) {
        val response = sendRequest(
            "session.delete",
            buildJsonObject { put("session_id", id) },
        )
        if (response["ok"]?.jsonPrimitive?.booleanOrNull != true) {
            _state.update { it.copy(error = responseError(response)) }
            if (responseErrorCode(response) == "NotFound") {
                if (_state.value.sessionId == id) {
                    currentAssistantMessageId = null
                    _state.update {
                        it.copy(
                            sessionId = null,
                            messages = emptyList(),
                            approval = null,
                            approvalSubmitting = false,
                            running = false,
                            error = null,
                            status = "ready",
                        )
                    }
                    createSession()
                } else {
                    fetchSessions()
                }
            }
            return
        }
        currentAssistantMessageId = null
        if (_state.value.sessionId == id) {
            _state.update {
                it.copy(
                    sessionId = null,
                    messages = emptyList(),
                    approval = null,
                    approvalSubmitting = false,
                    running = false,
                    error = null,
                    status = "ready",
                )
            }
            createSession()
        } else {
            fetchSessions()
        }
    }

    private suspend fun fetchSessions() {
        val generation = ++sessionsRequestGeneration
        _state.update { it.copy(sessionsLoading = true) }
        try {
            val response = sendRequest("session.list", buildJsonObject {})
            if (generation != sessionsRequestGeneration) return
            if (response["ok"]?.jsonPrimitive?.booleanOrNull != true) {
                _state.update { it.copy(error = responseError(response)) }
                return
            }
            val sessions = runCatching {
                response["result"]?.jsonObject
                    ?.get("sessions")
                    ?.jsonArray
                    ?.mapNotNull { element ->
                        runCatching {
                            val obj = element.jsonObject
                            val id = obj["id"]?.jsonPrimitive?.contentOrNull
                            if (id.isNullOrBlank()) {
                                null
                            } else {
                                UiSession(
                                    id = id,
                                    createdAt = obj["created_at"]?.jsonPrimitive?.longOrNull
                                        ?: obj["created_at"]?.jsonPrimitive?.contentOrNull?.toLongOrNull()
                                        ?: 0L,
                                )
                            }
                        }.getOrNull()
                    }
            }.getOrNull()
            if (sessions == null) {
                _state.update { it.copy(error = "session.list returned invalid data") }
                return
            }
            if (generation != sessionsRequestGeneration) return
            _state.update { it.copy(sessions = sessions) }
        } finally {
            if (generation == sessionsRequestGeneration) {
                _state.update { it.copy(sessionsLoading = false) }
            }
        }
    }

    private fun replayMessages(
        events: List<JsonObject>,
        interruptedCalls: List<String>,
        interruptedTurns: List<String> = emptyList(),
    ): List<UiMessage> {
        val messages = mutableListOf<UiMessage>()
        val seenToolCalls = mutableSetOf<String>()
        events.forEachIndexed { index, event ->
            val type = event["type"]?.jsonPrimitive?.contentOrNull ?: return@forEachIndexed
            val data = event["data"]?.jsonObject
            val seq = event["seq"]?.jsonPrimitive?.contentOrNull ?: index.toString()
            when (type) {
                "user.message" -> {
                    val text = data?.get("text")?.jsonPrimitive?.contentOrNull.orEmpty()
                    messages += UiMessage("event-$seq-$index", "user", text)
                }
                "assistant.message" -> {
                    val text = data?.get("text")?.jsonPrimitive?.contentOrNull.orEmpty()
                    if (text.isNotBlank()) {
                        messages += UiMessage("event-$seq-$index", "assistant", text)
                    }
                }
                "tool.result" -> {
                    val callId = data?.get("call_id")?.jsonPrimitive?.contentOrNull ?: return@forEachIndexed
                    seenToolCalls += callId
                    val ok = data?.get("ok")?.jsonPrimitive?.booleanOrNull == true
                    val content = data?.get("content")?.jsonPrimitive?.contentOrNull
                    val error = data?.get("error")?.jsonObject
                    val text = toolResultText(ok, content, error)
                    val id = "tool-$callId"
                    val existing = messages.indexOfFirst { it.id == id }
                    if (existing >= 0) {
                        messages[existing] = UiMessage(id, "tool", text)
                    } else {
                        messages += UiMessage(id, "tool", text)
                    }
                }
                "turn.finished" -> {
                    val status = data?.get("status")?.jsonPrimitive?.contentOrNull ?: "completed"
                    val error = data?.get("error")?.jsonObject
                    val reason = data?.get("reason")?.jsonPrimitive?.contentOrNull
                    val message = if (error != null) {
                        val code = error["code"]?.jsonPrimitive?.contentOrNull
                        val text = error["message"]?.jsonPrimitive?.contentOrNull
                        listOfNotNull(code, text).joinToString(": ")
                    } else {
                        null
                    }
                    when {
                        !message.isNullOrBlank() -> messages += UiMessage(
                            "event-$seq-$index",
                            "status",
                            message,
                        )
                        status == "cancelled" -> messages += UiMessage(
                            "event-$seq-$index",
                            "cancel",
                            reason ?: "cancelled",
                        )
                        status == "failed" -> messages += UiMessage(
                            "event-$seq-$index",
                            "status",
                            reason ?: "failed",
                        )
                    }
                }
            }
        }
        interruptedCalls.forEach { callId ->
            if (callId.isNotBlank() && seenToolCalls.add(callId)) {
                messages += UiMessage("tool-$callId", "tool", "interrupted: $callId")
            }
        }
        interruptedTurns.forEach { turnId ->
            if (turnId.isNotBlank()) {
                messages += UiMessage(
                    "interrupted-$turnId",
                    "cancel",
                    "interrupted turn $turnId (no turn.finished)",
                )
            }
        }
        return messages
    }

    private fun toolResultText(ok: Boolean, content: String?, error: JsonObject?): String {
        if (ok) return content.orEmpty().ifBlank { "ok" }
        val code = error?.get("code")?.jsonPrimitive?.contentOrNull
        val message = error?.get("message")?.jsonPrimitive?.contentOrNull
        return listOfNotNull(code, message, content).joinToString(": ").ifBlank { "tool failed" }
    }

    fun sendMessage() {
        val snapshot = _state.value
        if (snapshot.running || !snapshot.connected) return
        val sessionId = snapshot.sessionId
        if (sessionId == null) {
            _state.update { it.copy(error = "no active session") }
            return
        }
        val text = snapshot.input.trim()
        if (text.isEmpty()) return
        if (snapshot.model.isBlank()) {
            _state.update { it.copy(error = "select or enter a model id first") }
            return
        }
        val promptId = UUID.randomUUID().toString()
        val model = snapshot.model.trim()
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
                    put("model", model)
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
        val snapshot = _state.value
        val approval = snapshot.approval ?: return
        if (snapshot.approvalSubmitting) return
        _state.update { it.copy(approvalSubmitting = true) }
        viewModelScope.launch {
            val response = sendRequest(
                "approval.respond",
                buildJsonObject {
                    put("request_id", approval.requestId)
                    put("allow", allow)
                },
            )
            val ok = response["ok"]?.jsonPrimitive?.booleanOrNull == true
            if (ok) {
                _state.update { state ->
                    if (state.approval?.requestId == approval.requestId) {
                        state.copy(approval = null, approvalSubmitting = false)
                    } else {
                        state.copy(approvalSubmitting = false)
                    }
                }
            } else if (responseErrorCode(response) == "NotFound") {
                _state.update { state ->
                    if (state.approval?.requestId == approval.requestId) {
                        state.copy(approval = null, approvalSubmitting = false)
                    } else {
                        state.copy(approvalSubmitting = false)
                    }
                }
            } else {
                _state.update {
                    it.copy(approvalSubmitting = false, error = responseError(response))
                }
            }
        }
    }

    private suspend fun start() {
        currentAssistantMessageId = null
        _state.update {
            it.copy(
                connecting = true,
                connected = false,
                sessionId = null,
                messages = emptyList(),
                sessions = emptyList(),
                sessionsOpen = false,
                sessionsLoading = false,
                sessionBusy = false,
                running = false,
                approval = null,
                approvalSubmitting = false,
                status = "connecting",
                error = null,
            )
        }
        val connected = runtime.connect()
        if (connected.isFailure) {
            _state.update {
                it.copy(
                    connected = false,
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
                models = models,
                error = if (models.isEmpty()) it.error ?: "router returned no models" else null,
            )
        }
        createSession()
        if (_state.value.sessionId == null) {
            _state.update {
                it.copy(
                    connected = false,
                    connecting = false,
                    status = "error",
                    error = it.error ?: "session creation failed",
                )
            }
            return
        }
        _state.update { it.copy(connecting = false, status = "ready") }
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
                approvalSubmitting = false,
                running = false,
                sessionsOpen = false,
                error = if (it.models.isEmpty()) it.error else null,
                status = "ready",
            )
        }
        fetchSessions()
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
                approvalSubmitting = false,
                sessionsLoading = false,
                sessionsOpen = false,
                status = "disconnected",
                error = "server connection lost",
            )
        }
    }

    private fun handleEvent(raw: String) {
        val event = runCatching { Json.parseToJsonElement(raw).jsonObject }.getOrNull() ?: return
        val eventSession = event["session_id"]?.jsonPrimitive?.contentOrNull
        if (eventSession != null && eventSession != _state.value.sessionId) return
        when (event["type"]?.jsonPrimitive?.contentOrNull) {
            "turn.started" -> {
                _state.update { it.copy(running = true, status = "thinking", error = null) }
            }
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
            }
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
            }
            "tool.started" -> {
                val callId = event["call_id"]?.jsonPrimitive?.contentOrNull ?: return
                val name = event["name"]?.jsonPrimitive?.contentOrNull ?: "tool"
                upsertToolMessage(callId, "running: $name")
            }
            "tool.result" -> {
                val callId = event["call_id"]?.jsonPrimitive?.contentOrNull ?: return
                val ok = event["ok"]?.jsonPrimitive?.booleanOrNull == true
                val content = event["content"]?.jsonPrimitive?.contentOrNull
                val error = event["error"]?.jsonObject
                upsertToolMessage(callId, toolResultText(ok, content, error))
                if (callId.isNotEmpty()) {
                    _state.update { state ->
                        if (state.approval?.callId == callId) {
                            state.copy(approval = null, approvalSubmitting = false)
                        } else {
                            state
                        }
                    }
                }
            }
            "approval.requested" -> {
                val requestId = event["request_id"]?.jsonPrimitive?.contentOrNull ?: return
                val callId = event["call_id"]?.jsonPrimitive?.contentOrNull.orEmpty()
                val tool = event["tool"]?.jsonPrimitive?.contentOrNull ?: "tool"
                val summary = event["summary"]?.jsonPrimitive?.contentOrNull ?: ""
                _state.update {
                    it.copy(
                        approval = UiApproval(requestId, tool, summary, callId),
                        approvalSubmitting = false,
                    )
                }
            }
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
                        state.messages + UiMessage(UUID.randomUUID().toString(), "cancel", reason ?: "cancelled")
                    } else if (status == "failed") {
                        state.messages + UiMessage(UUID.randomUUID().toString(), "status", reason ?: "failed")
                    } else {
                        state.messages
                    }
                    state.copy(
                        running = false,
                        status = status,
                        approval = null,
                        approvalSubmitting = false,
                        messages = nextMessages,
                    )
                }
            }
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

    private fun responseErrorCode(response: JsonObject): String? =
        response["error"]?.jsonObject?.get("code")?.jsonPrimitive?.contentOrNull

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
