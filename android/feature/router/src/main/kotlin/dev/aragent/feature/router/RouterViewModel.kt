package dev.aragent.feature.router

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.rpc.AgentRepository
import dev.aragent.core.routerui.RouterErrorCodes
import dev.aragent.core.routerui.RouterStatusParser
import dev.aragent.core.routerui.RouterUiState
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonElement

class RouterViewModel(private val repository: AgentRepository) : ViewModel() {

    private val _state = MutableStateFlow(RouterUiState())
    val state: StateFlow<RouterUiState> = _state.asStateFlow()

    private var pollJob: Job? = null

    /** Monotonic issue token for every status read (refresh/poll/start):
     *  a result applies only while its token is still the latest
     *  issued, so a slow earlier read can never overwrite a newer
     *  applied status (stale-writer race, review). start()/stop()
     *  bump it to invalidate reads issued before the operation. */
    private var statusRequestSeq = 0L

    init {
        // Poll until running instead of one-shot refresh (user QA after
        // process death): a single init status almost always catches the
        // transient starting/stopped of a cold bootstrap and latched
        // panelUrl=null forever, even after the router came up.
        pollUntilRunning(tolerateFailures = true)
    }

    fun refresh() {
        // Do NOT cancel pollJob here: the init poll may be the only
        // thing that observes a cold-start router reaching "running"
        // (cancelling it on a resume-refresh regressed process-death
        // recovery — review). Both apply real statuses, but writers are
        // conditional so a stale error path cannot clobber a fresh
        // running state (review): refresh results are generation-guarded,
        // a refresh failure never downgrades a running router, and
        // applyStatus clears transient NOT_READY/UNAVAILABLE errors.
        val requestId = ++statusRequestSeq
        viewModelScope.launch {
            repository.routerStatus()
                .onSuccess { element ->
                    if (requestId == statusRequestSeq) applyStatus(element, requestId)
                }
                .onFailure { error ->
                    if (requestId == statusRequestSeq) {
                        AragentLog.w(AragentLog.TAG_UI, "RouterViewModel.refresh failed", error)
                        _state.update { current ->
                            if (current.status == "running" && current.baseUrl != null) {
                                current.copy(busy = false)
                            } else {
                                current.copy(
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
        statusRequestSeq++
        pollJob?.cancel()
        pollJob = null
        _state.update { it.copy(busy = true, error = null) }
        viewModelScope.launch {
            repository.startRouter(configJson)
                .onSuccess { status ->
                    val requestId = ++statusRequestSeq
                    applyStatus(status, requestId)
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

    private fun pollUntilRunning(tolerateFailures: Boolean = false) {
        pollJob?.cancel()
        pollJob = viewModelScope.launch {
            repeat(MAX_POLLS) {
                val requestId = ++statusRequestSeq
                delay(POLL_INTERVAL_MS)
                val status = repository.routerStatus().getOrElse { error ->
                    AragentLog.w(AragentLog.TAG_UI, "RouterViewModel.poll failed", error)
                    if (!tolerateFailures) {
                        _state.update { current ->
                            if (requestId == statusRequestSeq) {
                                current.copy(
                                    busy = false,
                                    error = RouterErrorCodes.UNAVAILABLE,
                                )
                            } else {
                                // Token superseded (e.g. a resume refresh
                                // issued during the poll delay): the error
                                // belongs to the newer writer, but busy must
                                // always clear or start() latches forever.
                                current.copy(busy = false)
                            }
                        }
                        return@launch
                    }
                    return@getOrElse null
                }
                if (status != null) {
                    applyStatus(status, requestId)
                    if (_state.value.status == "running" && _state.value.baseUrl != null) {
                        _state.update { it.copy(busy = false) }
                        return@launch
                    }
                }
            }
            // Terminal NOT_READY only when no fresher writer already
            // reached running (a resume refresh may have beaten the poll).
            _state.update { current ->
                if (current.status == "running" && current.baseUrl != null) {
                    current.copy(busy = false)
                } else {
                    current.copy(busy = false, error = RouterErrorCodes.NOT_READY)
                }
            }
        }
    }

    fun stop() {
        AragentLog.i(AragentLog.TAG_UI, "RouterViewModel.stop")
        pollJob?.cancel()
        pollJob = null
        statusRequestSeq++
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

    private fun applyStatus(element: JsonElement, requestId: Long) {
        if (requestId != statusRequestSeq) return
        val snapshot = RouterStatusParser.parse(element, _state.value.expectedPort) ?: return
        _state.update { current ->
            val clearsOperationFailure = when (current.error) {
                RouterErrorCodes.START_FAILED -> snapshot.status == "running"
                RouterErrorCodes.STOP_FAILED -> snapshot.status != "running"
                else -> false
            }
            // A fresh successful status read supersedes transient
            // availability errors from the poll/refresh error paths.
            val clearsTransientError = current.error == RouterErrorCodes.NOT_READY ||
                current.error == RouterErrorCodes.UNAVAILABLE
            current.copy(
                status = snapshot.status,
                baseUrl = snapshot.baseUrl,
                panelUrl = snapshot.panelUrl,
                callbackPorts = snapshot.callbackPorts,
                error = if (clearsOperationFailure || clearsTransientError) null else current.error,
            )
        }
    }

    private companion object {
        const val MAX_POLLS = 30
        const val POLL_INTERVAL_MS = 500L
    }
}
