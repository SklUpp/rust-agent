package dev.aragent.agent

import dev.aragent.core.chatui.ChatModelOption
import dev.aragent.core.routerui.RouterErrorCodes
import dev.aragent.core.routerui.RouterStatusParser
import dev.aragent.core.routerui.RouterStatusSnapshot
import dev.aragent.core.routerui.RouterUiState
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.Json

/**
 * Router session lifecycle extracted from the ViewModel: router
 * start/stop/status polling (generation + refresh-token fencing),
 * the provider panel open/close and OpenCode key boundary, the
 * management-secret cache, and model-list refresh application.
 * Connectivity itself (`connect`/`start`) stays in the ViewModel;
 * this unit owns only the router-facing slice of `AgentChatUiState`
 * plus the `modelsLoading`/`error` fields its refresh writes.
 *
 * All router work is fenced by [routerGeneration]: start/stop/open/
 * close/disconnect bump it, and stale generations never write state.
 */
internal class RouterSessionController(
    private val runtime: AgentRuntime,
    private val state: MutableStateFlow<AgentChatUiState>,
    private val scope: CoroutineScope,
    private val fetchModelOptions: suspend () -> Result<List<ChatModelOption>>,
) {
    private var routerPollJob: Job? = null
    private var routerRefreshJob: Job? = null
    private var routerRefreshToken = 0
    private var routerGeneration = 0

    @Volatile
    private var cachedManagementSecret: String? = null

    @Volatile
    private var cachedOpenCodeKeyPresent: Boolean? = null

    /** Primes the secret caches after (re)connect, mirroring the old
     *  ViewModel `start()` warm-up call. Failures leave caches unset;
     *  the async open flow re-reads [AgentRuntime.openCodeKeyPresent]. */
    suspend fun primeSecretCaches() {
        cachedManagementSecret = try {
            runtime.managementSecret()
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            null
        }
        cachedOpenCodeKeyPresent = try {
            runtime.openCodeKeyPresent()
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            null
        }
    }

    /** Disconnect/teardown fence: bump the generation and cancel any
     *  in-flight router poll/refresh so nothing writes state after. */
    fun invalidate() {
        routerGeneration++
        routerPollJob?.cancel()
        routerPollJob = null
        cancelRouterRefresh()
    }

    fun openProviders() {
        if (!canNavigateToProviders(state.value)) return
        routerPollJob?.cancel()
        routerPollJob = null
        cancelRouterRefresh()
        val generation = ++routerGeneration
        state.update {
            it.copy(
                destination = AppDestination.Providers,
                router = RouterUiState(
                    expectedPort = AGENT_ROUTER_PORT,
                    openCodeKeyPresent = cachedOpenCodeKeyPresent ?: false,
                ),
            )
        }
        scope.launch {
            val present = runtime.openCodeKeyPresent()
            cachedOpenCodeKeyPresent = present
            if (generation != routerGeneration) return@launch
            state.update { current ->
                if (current.destination == AppDestination.Providers) {
                    current.copy(router = current.router.copy(openCodeKeyPresent = present))
                } else {
                    current
                }
            }
        }
        refreshRouterStatus()
    }

    fun closeProviders() {
        routerGeneration++
        routerPollJob?.cancel()
        routerPollJob = null
        cancelRouterRefresh()
        state.update { it.dismissProvidersDestination() }
    }

    suspend fun providerManagementSecret(): String =
        runtime.managementSecret().also { cachedManagementSecret = it }

    fun saveOpenCodeKey(value: String) {
        val generation = routerGeneration
        scope.launch {
            runtime.setOpenCodeKey(value)
            val present = runtime.openCodeKeyPresent()
            cachedOpenCodeKeyPresent = present
            if (generation != routerGeneration) return@launch
            state.update { it.copy(router = it.router.copy(openCodeKeyPresent = present)) }
            // Go side compares the env-key fingerprint with the running
            // instance's (router.go startRouterPayload) and restarts on
            // mismatch, so re-running start here applies the new key now
            // instead of waiting for a manual restart.
            if (state.value.destination == AppDestination.Providers && state.value.router.running) {
                startRouter()
            }
        }
    }

    fun clearOpenCodeKey() {
        val generation = routerGeneration
        scope.launch {
            runtime.setOpenCodeKey("")
            val present = runtime.openCodeKeyPresent()
            cachedOpenCodeKeyPresent = present
            if (generation != routerGeneration) return@launch
            state.update { it.copy(router = it.router.copy(openCodeKeyPresent = present)) }
        }
    }

    fun refreshRouterStatus() {
        routerRefreshJob?.cancel()
        routerRefreshJob = null
        val generation = routerGeneration
        val refreshToken = ++routerRefreshToken
        routerRefreshJob = scope.launch {
            val raw = runtime.routerStatus().getOrNull()
            val snapshot = raw?.let(::parseRouterSnapshot)
            if (refreshToken != routerRefreshToken || generation != routerGeneration) return@launch
            if (state.value.destination != AppDestination.Providers) return@launch
            if (snapshot == null) {
                state.update { current ->
                    if (
                        refreshToken != routerRefreshToken ||
                        generation != routerGeneration ||
                        current.destination != AppDestination.Providers
                    ) {
                        current
                    } else {
                        current.copy(
                            router = current.router.copy(
                                expectedPort = AGENT_ROUTER_PORT,
                                status = "stopped",
                                baseUrl = null,
                                panelUrl = null,
                                error = RouterErrorCodes.UNAVAILABLE,
                            ),
                        )
                    }
                }
                return@launch
            }
            applyRefreshedRouterSnapshot(snapshot, generation, refreshToken)
        }
    }

    fun startRouter() {
        if (state.value.router.busy) return
        routerPollJob?.cancel()
        routerPollJob = null
        cancelRouterRefresh()
        val generation = ++routerGeneration
        state.update { it.copy(router = it.router.copy(busy = true, error = null)) }
        scope.launch {
            runtime.startRouter()
                .onSuccess { raw ->
                    if (generation != routerGeneration) return@launch
                    cancelRouterRefresh()
                    parseRouterSnapshot(raw)?.let(::applyRouterSnapshot)
                    val router = state.value.router
                    if (router.status == "running" && router.baseUrl != null) {
                        state.update { it.copy(router = it.router.copy(busy = false)) }
                    } else {
                        pollRouterUntilRunning(generation)
                    }
                }
                .onFailure {
                    if (generation != routerGeneration) return@launch
                    cancelRouterRefresh()
                    state.update {
                        it.copy(
                            router = it.router.copy(
                                busy = false,
                                error = RouterErrorCodes.START_FAILED,
                            ),
                        )
                    }
                }
        }
    }

    fun stopRouter() {
        routerPollJob?.cancel()
        routerPollJob = null
        cancelRouterRefresh()
        val generation = ++routerGeneration
        state.update { it.copy(router = it.router.copy(busy = true)) }
        scope.launch {
            runtime.stopRouter()
                .onSuccess { resultCode ->
                    if (generation != routerGeneration) return@launch
                    cancelRouterRefresh()
                    if (resultCode == 0) {
                        state.update { it.copy(router = it.router.copy(busy = false)) }
                        refreshRouterStatus()
                    } else {
                        state.update {
                            it.copy(
                                router = it.router.copy(
                                    busy = false,
                                    error = RouterErrorCodes.STOP_FAILED,
                                ),
                            )
                        }
                    }
                }
                .onFailure {
                    if (generation != routerGeneration) return@launch
                    cancelRouterRefresh()
                    state.update {
                        it.copy(
                            router = it.router.copy(
                                busy = false,
                                error = RouterErrorCodes.STOP_FAILED,
                            ),
                        )
                    }
                }
        }
    }

    private fun cancelRouterRefresh() {
        routerRefreshToken++
        routerRefreshJob?.cancel()
        routerRefreshJob = null
    }

    fun dismissRouterError() {
        state.update { it.copy(router = it.router.copy(error = null)) }
    }

    private fun pollRouterUntilRunning(generation: Int) {
        routerPollJob?.cancel()
        routerPollJob = scope.launch {
            repeat(MAX_ROUTER_POLLS) {
                delay(ROUTER_POLL_INTERVAL_MS)
                if (generation != routerGeneration) return@launch
                val raw = runtime.routerStatus().getOrElse {
                    if (generation == routerGeneration) {
                        cancelRouterRefresh()
                        state.update {
                            it.copy(
                                router = it.router.copy(
                                    busy = false,
                                    error = RouterErrorCodes.UNAVAILABLE,
                                ),
                            )
                        }
                    }
                    return@launch
                }
                val snapshot = parseRouterSnapshot(raw)
                if (snapshot != null && generation == routerGeneration) {
                    applyRouterSnapshot(snapshot)
                    val router = state.value.router
                    if (router.status == "running" && router.baseUrl != null) {
                        cancelRouterRefresh()
                        state.update { it.copy(router = it.router.copy(busy = false)) }
                        return@launch
                    }
                }
            }
            if (generation == routerGeneration) {
                cancelRouterRefresh()
                state.update {
                    it.copy(
                        router = it.router.copy(
                            busy = false,
                            error = RouterErrorCodes.NOT_READY,
                        ),
                    )
                }
            }
        }
    }

    private fun applyRouterSnapshot(snapshot: RouterStatusSnapshot) {
        state.update { current -> mergeRouterSnapshot(current, snapshot) }
    }

    private fun applyRefreshedRouterSnapshot(
        snapshot: RouterStatusSnapshot,
        generation: Int,
        refreshToken: Int,
    ) {
        state.update { current ->
            if (
                refreshToken != routerRefreshToken ||
                generation != routerGeneration ||
                current.destination != AppDestination.Providers
            ) {
                current
            } else {
                mergeRouterSnapshot(current, snapshot)
            }
        }
    }

    fun refreshModels() {
        val snapshot = state.value
        if (snapshot.connecting || snapshot.modelsLoading) return
        state.update { it.copy(modelsLoading = true) }
        scope.launch {
            fetchModelOptions().fold(
                onSuccess = { options -> applyModelOptions(options) },
                onFailure = { failure ->
                    state.update {
                        it.copy(
                            modelsLoading = false,
                            error = failure.message ?: "failed to load models",
                        )
                    }
                },
            )
        }
    }

    fun applyModels(models: List<String>) {
        applyModelOptions(
            models.map { id ->
                ChatModelOption(
                    provider = state.value.modelProviders[id].orEmpty(),
                    modelId = id,
                    displayName = state.value.modelDisplayNames[id].orEmpty(),
                )
            },
        )
    }

    fun applyModelOptions(options: List<ChatModelOption>) {
        state.update { current -> withModelOptions(current, options) }
    }
}

private const val MAX_ROUTER_POLLS = 30
private const val ROUTER_POLL_INTERVAL_MS = 500L

internal fun parseRouterSnapshot(raw: String): RouterStatusSnapshot? = runCatching {
    RouterStatusParser.parse(
        Json.parseToJsonElement(raw),
        AGENT_ROUTER_PORT,
    )
}.getOrNull()

/** Merges a router status snapshot into state, clearing a stale
 *  start/stop operation failure once the observed status proves the
 *  operation settled (running clears START_FAILED; anything else
 *  clears STOP_FAILED). */
internal fun mergeRouterSnapshot(
    current: AgentChatUiState,
    snapshot: RouterStatusSnapshot,
): AgentChatUiState {
    val router = current.router
    val clearsOperationFailure = when (router.error) {
        RouterErrorCodes.START_FAILED -> snapshot.status == "running"
        RouterErrorCodes.STOP_FAILED -> snapshot.status != "running"
        else -> false
    }
    return current.copy(
        router = router.copy(
            expectedPort = AGENT_ROUTER_PORT,
            status = snapshot.status,
            baseUrl = snapshot.baseUrl,
            panelUrl = snapshot.panelUrl,
            callbackPorts = snapshot.callbackPorts,
            error = if (clearsOperationFailure) null else router.error,
        ),
    )
}
