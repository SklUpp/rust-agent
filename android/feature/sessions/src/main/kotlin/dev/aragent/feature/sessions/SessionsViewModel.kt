package dev.aragent.feature.sessions

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.rpc.AgentRepository
import dev.aragent.core.data.rpc.RpcCommand
import dev.aragent.core.data.rpc.RpcFrame
import dev.aragent.core.data.rpc.RpcFrameTypes
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive
import java.io.File

data class SessionEntry(
    val name: String,
    val path: String,
    val modified: Long,
)

data class ModelOption(
    val provider: String,
    val modelId: String,
) {
    val label: String get() = "$provider/$modelId"
}

data class SessionsUiState(
    val sessionId: String? = null,
    val sessionName: String? = null,
    val sessionFile: String? = null,
    val currentModel: String? = null,
    val streaming: Boolean = false,
    val models: List<ModelOption> = emptyList(),
    val sessions: List<SessionEntry> = emptyList(),
    val selectedSessionPath: String? = null,
    val status: String? = null,
    val error: String? = null,
)

class SessionsViewModel(
    private val repository: AgentRepository,
    private val sessionsDir: File,
) : ViewModel() {

    private val _state = MutableStateFlow(SessionsUiState())
    val state: StateFlow<SessionsUiState> = _state.asStateFlow()

    init {
        viewModelScope.launch { repository.frames.collect(::handleFrame) }
        refresh()
        loadModels()
        loadSessions()
    }

    fun loadSessions() {
        val entries = runCatching {
            sessionsDir.listFiles()
                ?.asSequence()
                ?.filter { it.isFile && it.name.endsWith(".jsonl") }
                ?.sortedByDescending { it.lastModified() }
                ?.take(MAX_SESSIONS)
                ?.map { SessionEntry(formatSessionTitle(it.name), it.absolutePath, it.lastModified()) }
                ?.toList()
                .orEmpty()
        }.getOrDefault(emptyList())
        _state.update { it.copy(sessions = entries) }
    }

    fun selectSession(path: String) {
        _state.update { it.copy(selectedSessionPath = path) }
    }

    fun resumeSelectedSession() {
        val path = _state.value.selectedSessionPath ?: return
        switchSession(path)
    }

    fun forkSelectedSession() {
        val path = _state.value.selectedSessionPath ?: _state.value.sessionFile ?: return
        viewModelScope.launch {
            repository.send(RpcCommand.NewSession(parentSession = path))
                .onSuccess {
                    _state.update { it.copy(status = "Forked session") }
                    refresh()
                    loadSessions()
                }
                .onFailure(::fail)
        }
    }

    fun refresh() {
        viewModelScope.launch {
            repository.state()
                .onSuccess(::applyState)
                .onFailure { error ->
                    _state.update { it.copy(error = error.message ?: "state unavailable") }
                }
        }
    }

    fun loadModels() {
        AragentLog.i(AragentLog.TAG_UI, "SessionsViewModel.loadModels")
        viewModelScope.launch {
            repository.send(RpcCommand.GetAvailableModels())
                .onFailure { error ->
                    AragentLog.w(AragentLog.TAG_UI, "SessionsViewModel.loadModels failed", error)
                    _state.update { it.copy(error = error.message ?: "models unavailable") }
                }
        }
    }

    fun newSession() {
        AragentLog.i(AragentLog.TAG_UI, "SessionsViewModel.newSession")
        viewModelScope.launch {
            repository.send(RpcCommand.NewSession())
                .onSuccess {
                    _state.update { it.copy(status = "New session created", selectedSessionPath = null) }
                    refresh()
                    loadSessions()
                }
                .onFailure(::fail)
        }
    }

    fun switchSession(sessionPath: String) {
        val path = sessionPath.trim()
        if (path.isEmpty()) return
        AragentLog.i(AragentLog.TAG_UI, "SessionsViewModel.switchSession path=${File(path).name}")
        viewModelScope.launch {
            repository.send(RpcCommand.SwitchSession(sessionPath = path))
                .onSuccess {
                    _state.update { it.copy(status = "Session switched", selectedSessionPath = path) }
                    refresh()
                }
                .onFailure(::fail)
        }
    }

    fun setModel(provider: String, modelId: String) {
        if (provider.isBlank() || modelId.isBlank()) return
        AragentLog.i(AragentLog.TAG_UI, "SessionsViewModel.setModel $provider/$modelId")
        viewModelScope.launch {
            repository.send(RpcCommand.SetModel(provider = provider, modelId = modelId))
                .onSuccess {
                    _state.update { it.copy(status = "Model set to $provider/$modelId") }
                    refresh()
                }
                .onFailure(::fail)
        }
    }

    fun branch(entryId: String) {
        val id = entryId.trim()
        if (id.isEmpty()) return
        viewModelScope.launch {
            repository.send(RpcCommand.Branch(entryId = id))
                .onSuccess { _state.update { it.copy(status = "Branched at $id") } }
                .onFailure(::fail)
        }
    }

    fun dismissError() {
        _state.update { it.copy(error = null) }
    }

    private fun handleFrame(frame: RpcFrame) {
        when {
            frame.type == RpcFrameTypes.READY -> {
                refresh()
                loadModels()
            }
            frame.type == RpcFrameTypes.AGENT_END ->
                _state.update { it.copy(streaming = false) }
            frame.type == RpcFrameTypes.RESPONSE &&
                frame.command == "get_available_models" &&
                frame.success == true -> {
                val models = parseModels(frame.data)
                _state.update { it.copy(models = models) }
            }
            frame.type == RpcFrameTypes.RESPONSE && frame.success == false ->
                fail(IllegalStateException(frame.error ?: "command failed"))
        }
    }

    private fun applyState(element: JsonElement) {
        val objectValue = element as? JsonObject ?: return
        val model = objectValue["model"] as? JsonObject
        val modelLabel = model?.let {
            val provider = it["provider"]?.jsonPrimitive?.contentOrNull
            val id = it["id"]?.jsonPrimitive?.contentOrNull
                ?: it["modelId"]?.jsonPrimitive?.contentOrNull
            if (provider != null && id != null) "$provider/$id" else null
        }
        _state.update {
            it.copy(
                sessionId = objectValue["sessionId"]?.jsonPrimitive?.contentOrNull,
                sessionName = objectValue["sessionName"]?.jsonPrimitive?.contentOrNull,
                sessionFile = objectValue["sessionFile"]?.jsonPrimitive?.contentOrNull,
                currentModel = modelLabel,
                streaming = objectValue["isStreaming"]?.jsonPrimitive?.contentOrNull == "true",
            )
        }
    }

    private fun parseModels(element: JsonElement?): List<ModelOption> {
        val array = when (element) {
            is JsonArray -> element
            is JsonObject -> element["models"] as? JsonArray
            else -> null
        } ?: return emptyList()
        return array.mapNotNull { item ->
            val objectValue = item as? JsonObject ?: return@mapNotNull null
            val provider = objectValue["provider"]?.jsonPrimitive?.contentOrNull
                ?: return@mapNotNull null
            val id = objectValue["id"]?.jsonPrimitive?.contentOrNull
                ?: objectValue["modelId"]?.jsonPrimitive?.contentOrNull
                ?: return@mapNotNull null
            ModelOption(provider = provider, modelId = id)
        }
    }
    fun dismissStatus() {
        _state.update { it.copy(status = null) }
    }

    private fun fail(error: Throwable) {
        _state.update { it.copy(error = error.message ?: "session command failed") }
    }
    private companion object {
        private fun formatSessionTitle(filename: String): String {
            val stem = filename.removeSuffix(".jsonl")
            val parts = stem.split('_', limit = 2)
            if (parts.size == 2 && parts[0].contains('T')) {
                val compactTime = parts[0].replace('T', ' ').take(16)
                val shortId = parts[1].take(8)
                return "$compactTime · $shortId"
            }
            return stem
        }

        const val MAX_SESSIONS = 200
    }
}
