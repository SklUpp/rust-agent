package dev.aragent.feature.router

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.aragent.core.data.rpc.AgentRepository
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive

data class RouterUiState(
    val status: String = "stopped",
    val baseUrl: String? = null,
    val panelUrl: String? = null,
    val callbackPorts: String = "",
    val busy: Boolean = false,
    val error: String? = null,
)

class RouterViewModel(private val repository: AgentRepository) : ViewModel() {

    private val _state = MutableStateFlow(RouterUiState())
    val state: StateFlow<RouterUiState> = _state.asStateFlow()

    init {
        refresh()
    }

    fun refresh() {
        viewModelScope.launch {
            repository.routerStatus()
                .onSuccess(::applyStatus)
                .onFailure { error ->
                    _state.update {
                        it.copy(status = "stopped", error = error.message ?: "router unavailable")
                    }
                }
        }
    }

    fun start(configJson: String?) {
        if (configJson == null) {
            _state.update { it.copy(error = "Router config unavailable") }
            return
        }
        _state.update { it.copy(busy = true, error = null) }
        viewModelScope.launch {
            repository.startRouter(configJson)
                .onSuccess { status ->
                    applyStatus(status)
                    if (status["status"]?.jsonPrimitive?.contentOrNull == "running") {
                        _state.update { it.copy(busy = false) }
                    } else {
                        pollUntilRunning(attempt = 0)
                    }
                }
                .onFailure { error ->
                    _state.update {
                        it.copy(busy = false, error = error.message ?: "router start failed")
                    }
                }
        }
    }

    private fun pollUntilRunning(attempt: Int) {
        if (attempt >= MAX_POLLS) {
            _state.update { it.copy(busy = false, error = "router did not reach running") }
            return
        }
        viewModelScope.launch {
            kotlinx.coroutines.delay(POLL_INTERVAL_MS)
            repository.routerStatus()
                .onSuccess { status ->
                    applyStatus(status)
                    val running = (status as? JsonObject)?.get("status")
                        ?.jsonPrimitive?.contentOrNull == "running"
                    if (running) {
                        _state.update { it.copy(busy = false) }
                    } else {
                        pollUntilRunning(attempt + 1)
                    }
                }
                .onFailure { error ->
                    _state.update {
                        it.copy(busy = false, error = error.message ?: "router unavailable")
                    }
                }
        }
    }

    fun stop() {
        _state.update { it.copy(busy = true) }
        viewModelScope.launch {
            repository.stopRouter()
            _state.update { it.copy(busy = false) }
            refresh()
        }
    }

    fun dismissError() {
        _state.update { it.copy(error = null) }
    }

    private fun applyStatus(element: JsonElement) {
        val objectValue = element as? JsonObject ?: return
        val status = objectValue["status"]?.jsonPrimitive?.contentOrNull ?: "unknown"
        val baseUrl = objectValue["baseUrl"]?.jsonPrimitive?.contentOrNull
        _state.update {
            it.copy(
                status = status,
                baseUrl = baseUrl,
                panelUrl = baseUrl?.let(RouterUrlGuard::panelUrl),
                callbackPorts = objectValue["callbackPorts"]?.toString().orEmpty(),
            )
        }
    }

    private companion object {
        const val MAX_POLLS = 30
        const val POLL_INTERVAL_MS = 500L
    }
}
