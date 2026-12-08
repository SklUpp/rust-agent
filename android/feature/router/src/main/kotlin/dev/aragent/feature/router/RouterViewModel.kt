package dev.aragent.feature.router

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.router.RouterConfigFactory
import dev.aragent.core.data.rpc.AgentRepository
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonPrimitive

data class OAuthCallbackPort(
    val provider: String,
    val port: Int,
    val bound: Boolean,
    val error: String? = null,
)

data class RouterUiState(
    val status: String = "stopped",
    val expectedPort: Int = RouterConfigFactory.DEFAULT_PORT,
    val baseUrl: String? = null,
    val panelUrl: String? = null,
    val callbackPorts: List<OAuthCallbackPort> = emptyList(),
    val busy: Boolean = false,
    val error: String? = null,
) {
    val running: Boolean get() = status == "running"
}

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
                        it.copy(
                            status = "stopped",
                            baseUrl = null,
                            panelUrl = null,
                            busy = false,
                            error = error.message ?: "router unavailable",
                        )
                    }
                }
        }
    }

    fun start(configJson: String?) {
        if (_state.value.busy) return
        if (configJson == null) {
            AragentLog.w(AragentLog.TAG_UI, "RouterViewModel.start skipped: config unavailable")
            _state.update { it.copy(error = "Router config unavailable") }
            return
        }
        AragentLog.i(AragentLog.TAG_UI, "RouterViewModel.start")
        _state.update { it.copy(busy = true, error = null) }
        viewModelScope.launch {
            repository.startRouter(configJson)
                .onSuccess { status ->
                    applyStatus(status)
                    val ready = _state.value.status == "running" && _state.value.baseUrl != null
                    AragentLog.i(AragentLog.TAG_UI, "RouterViewModel.start ready=$ready status=${_state.value.status}")
                    if (ready) {
                        _state.update { it.copy(busy = false) }
                    } else {
                        pollUntilRunning(attempt = 0)
                    }
                }
                .onFailure { error ->
                    AragentLog.e(AragentLog.TAG_UI, "RouterViewModel.start failed", error)
                    _state.update {
                        it.copy(busy = false, error = error.message ?: "router start failed")
                    }
                }
        }
    }

    private fun pollUntilRunning(attempt: Int) {
        if (attempt >= MAX_POLLS) {
            _state.update {
                it.copy(busy = false, error = "router did not report a running base URL")
            }
            return
        }
        viewModelScope.launch {
            kotlinx.coroutines.delay(POLL_INTERVAL_MS)
            repository.routerStatus()
                .onSuccess { status ->
                    applyStatus(status)
                    val running = _state.value.status == "running" &&
                        _state.value.baseUrl != null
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
        AragentLog.i(AragentLog.TAG_UI, "RouterViewModel.stop")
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
        val baseUrl = if (status == "running") {
            objectValue["baseUrl"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }
        } else {
            null
        }
        val ports = (objectValue["callbackPorts"] as? JsonArray)?.mapNotNull { item ->
            val obj = item as? JsonObject ?: return@mapNotNull null
            val provider = obj["provider"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null
            val port = obj["port"]?.jsonPrimitive?.intOrNull ?: return@mapNotNull null
            val bound = obj["bound"]?.jsonPrimitive?.booleanOrNull == true
            val error = obj["error"]?.jsonPrimitive?.contentOrNull
            OAuthCallbackPort(provider = provider, port = port, bound = bound, error = error)
        }.orEmpty()
        _state.update {
            it.copy(
                status = status,
                baseUrl = baseUrl,
                panelUrl = baseUrl?.let { url -> RouterUrlGuard.panelUrl(url, it.expectedPort) },
                callbackPorts = ports,
            )
        }
    }

    private companion object {
        const val MAX_POLLS = 30
        const val POLL_INTERVAL_MS = 500L
    }
}
