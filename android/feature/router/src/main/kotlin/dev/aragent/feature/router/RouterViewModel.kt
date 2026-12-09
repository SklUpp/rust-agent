package dev.aragent.feature.router

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.router.RouterConfigFactory
import dev.aragent.core.data.rpc.AgentRepository
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonElement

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

/** Stable codes for localized UI copy; exception detail is logged separately. */
internal object RouterErrorCodes {
    const val UNAVAILABLE = "router.unavailable"
    const val CONFIG_UNAVAILABLE = "router.config_unavailable"
    const val START_FAILED = "router.start_failed"
    const val STOP_FAILED = "router.stop_failed"
    const val NOT_READY = "router.not_ready"
}

class RouterViewModel(private val repository: AgentRepository) : ViewModel() {

    private val _state = MutableStateFlow(RouterUiState())
    val state: StateFlow<RouterUiState> = _state.asStateFlow()

    private var pollJob: Job? = null

    init {
        refresh()
    }

    fun refresh() {
        viewModelScope.launch {
            repository.routerStatus()
                .onSuccess(::applyStatus)
                .onFailure { error ->
                    AragentLog.w(AragentLog.TAG_UI, "RouterViewModel.refresh failed", error)
                    _state.update {
                        it.copy(
                            status = "stopped",
                            baseUrl = null,
                            panelUrl = null,
                            busy = false,
                            error = RouterErrorCodes.UNAVAILABLE,
                        )
                    }
                }
        }
    }

    fun start(configJson: String?) {
        if (_state.value.busy) return
        if (configJson == null) {
            AragentLog.w(AragentLog.TAG_UI, "RouterViewModel.start skipped: config unavailable")
            _state.update { it.copy(error = RouterErrorCodes.CONFIG_UNAVAILABLE) }
            return
        }
        AragentLog.i(AragentLog.TAG_UI, "RouterViewModel.start")
        pollJob?.cancel()
        pollJob = null
        _state.update { it.copy(busy = true, error = null) }
        viewModelScope.launch {
            repository.startRouter(configJson)
                .onSuccess { status ->
                    applyStatus(status)
                    val ready = _state.value.status == "running" && _state.value.baseUrl != null
                    AragentLog.i(
                        AragentLog.TAG_UI,
                        "RouterViewModel.start ready=$ready status=${_state.value.status}",
                    )
                    if (ready) {
                        _state.update { it.copy(busy = false) }
                    } else {
                        pollUntilRunning()
                    }
                }
                .onFailure { error ->
                    AragentLog.e(AragentLog.TAG_UI, "RouterViewModel.start failed", error)
                    _state.update {
                        it.copy(
                            busy = false,
                            error = RouterErrorCodes.START_FAILED,
                        )
                    }
                }
        }
    }

    private fun pollUntilRunning() {
        pollJob?.cancel()
        pollJob = viewModelScope.launch {
            repeat(MAX_POLLS) {
                delay(POLL_INTERVAL_MS)
                val status = repository.routerStatus().getOrElse { error ->
                    AragentLog.w(AragentLog.TAG_UI, "RouterViewModel.poll failed", error)
                    _state.update {
                        it.copy(
                            busy = false,
                            error = RouterErrorCodes.UNAVAILABLE,
                        )
                    }
                    return@launch
                }
                applyStatus(status)
                if (_state.value.status == "running" && _state.value.baseUrl != null) {
                    _state.update { it.copy(busy = false) }
                    return@launch
                }
            }
            _state.update {
                it.copy(busy = false, error = RouterErrorCodes.NOT_READY)
            }
        }
    }

    fun stop() {
        AragentLog.i(AragentLog.TAG_UI, "RouterViewModel.stop")
        pollJob?.cancel()
        pollJob = null
        _state.update { it.copy(busy = true) }
        viewModelScope.launch {
            repository.stopRouter()
                .onSuccess {
                    _state.update { it.copy(busy = false) }
                    refresh()
                }
                .onFailure { error ->
                    AragentLog.w(AragentLog.TAG_UI, "RouterViewModel.stop failed", error)
                    _state.update {
                        it.copy(
                            busy = false,
                            error = RouterErrorCodes.STOP_FAILED,
                        )
                    }
                }
        }
    }

    fun dismissError() {
        _state.update { it.copy(error = null) }
    }

    private fun applyStatus(element: JsonElement) {
        val snapshot = RouterStatusParser.parse(element, _state.value.expectedPort) ?: return
        _state.update { current ->
            val clearsOperationFailure = when (current.error) {
                RouterErrorCodes.START_FAILED -> snapshot.status == "running"
                RouterErrorCodes.STOP_FAILED -> snapshot.status != "running"
                else -> false
            }
            current.copy(
                status = snapshot.status,
                baseUrl = snapshot.baseUrl,
                panelUrl = snapshot.panelUrl,
                callbackPorts = snapshot.callbackPorts,
                error = if (clearsOperationFailure) null else current.error,
            )
        }
    }

    private companion object {
        const val MAX_POLLS = 30
        const val POLL_INTERVAL_MS = 500L
    }
}
