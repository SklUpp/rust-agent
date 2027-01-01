package dev.aragent.agent

import dev.aragent.core.chatui.ChatModelOption
import dev.aragent.core.chatui.effectiveThinkingLevels
import dev.aragent.core.chatui.normalizeCustomThinkingLevel
import dev.aragent.core.chatui.resolveCurrentThinkingLevel
import dev.aragent.core.diagnostics.DiagLog
import dev.aragent.core.routerui.RouterErrorCodes
import dev.aragent.core.routerui.RouterStatusParser
import dev.aragent.core.routerui.RouterStatusSnapshot
import dev.aragent.core.routerui.RouterUiState
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.ProviderException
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
    private var modelRetryJob: Job? = null
    private var manualModelRefreshJob: Job? = null
    private var routerGeneration = 0
    private var modelGeneration = 0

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
        modelGeneration++
        routerPollJob?.cancel()
        routerPollJob = null
        cancelRouterRefresh()
        cancelModelRetry()
        cancelManualModelRefresh()
        if (state.value.modelsLoading) clearModelsLoading()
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
            val present = readOpenCodeKeyPresent() ?: cachedOpenCodeKeyPresent ?: false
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
        updateOpenCodeKey(
            value = value,
            failureEvent = "opencode_key_save_failed",
            failureMessage = "OpenCode key save failed",
            fallbackError = "failed to save OpenCode key",
        )
    }

    fun clearOpenCodeKey() {
        updateOpenCodeKey(
            value = "",
            failureEvent = "opencode_key_clear_failed",
            failureMessage = "OpenCode key clear failed",
            fallbackError = "failed to clear OpenCode key",
        )
    }

    private fun updateOpenCodeKey(
        value: String,
        failureEvent: String,
        failureMessage: String,
        fallbackError: String,
    ) {
        val generation = routerGeneration
        scope.launch {
            try {
                runtime.setOpenCodeKey(value)
            } catch (error: CancellationException) {
                throw error
            } catch (error: IOException) {
                onOpenCodeKeyUpdateFailed(error, generation, failureEvent, failureMessage, fallbackError)
                return@launch
            } catch (error: GeneralSecurityException) {
                onOpenCodeKeyUpdateFailed(error, generation, failureEvent, failureMessage, fallbackError)
                return@launch
            } catch (error: ProviderException) {
                // AndroidKeyStore reports provider failures as an
                // unchecked ProviderException; without this clause the
                // error path would crash the UI process instead of
                // surfacing "save failed".
                onOpenCodeKeyUpdateFailed(error, generation, failureEvent, failureMessage, fallbackError)
                return@launch
            } catch (error: SecurityException) {
                onOpenCodeKeyUpdateFailed(error, generation, failureEvent, failureMessage, fallbackError)
                return@launch
            }
            val present = readOpenCodeKeyPresent() ?: cachedOpenCodeKeyPresent ?: false
            cachedOpenCodeKeyPresent = present
            if (generation != routerGeneration) return@launch
            state.update { it.copy(router = it.router.copy(openCodeKeyPresent = present)) }
            // Go side compares the env-key fingerprint with the running
            // instance's (router.go startRouterPayload) and restarts on
            // mismatch, so re-running start here applies the key change
            // now instead of waiting for a manual restart.
            if (state.value.destination == AppDestination.Providers && state.value.router.running) {
                startRouter()
            }
        }
    }

    private fun onOpenCodeKeyUpdateFailed(
        error: Exception,
        generation: Int,
        event: String,
        message: String,
        fallbackError: String,
    ) {
        // Never report a false "saved": surface the failure and skip
        // the present-flag update / router restart (callers return).
        DiagLog.w(
            "credentials",
            event,
            message,
            mapOf("err" to error.javaClass.simpleName),
            error,
        )
        if (generation != routerGeneration) return
        state.update {
            it.copy(
                router = it.router.copy(
                    error = error.message ?: fallbackError,
                ),
            )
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
        cancelModelRetry()
        cancelManualModelRefresh()
        val generation = ++routerGeneration
        modelGeneration++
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
                        scheduleModelRefreshRetry()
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
        cancelModelRetry()
        cancelManualModelRefresh()
        val generation = ++routerGeneration
        modelGeneration++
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

    /** Cancels a live model-retry job and clears its loading flag.
     *  Called on model-generation bumps (invalidate/router start/stop)
     *  so an orphaned retry cannot die on the generation fence and
     *  wedge `modelsLoading` (which would make manual refresh return
     *  early forever). Provider-panel open/close does not cancel it.
     *  A completed/absent job leaves state untouched, so a manual
     *  refresh in flight keeps owning the flag. */
    private fun cancelModelRetry() {
        val job = modelRetryJob ?: return
        modelRetryJob = null
        if (job.isActive) {
            job.cancel()
            if (manualModelRefreshJob?.isActive != true) {
                state.update { it.copy(modelsLoading = false) }
            }
        }
    }

    /** Cancels a live manual model refresh and clears its loading flag
     *  when no background retry owns it. Called on model-generation bumps
     *  (router start/stop/invalidate) so a stale fetch can neither write
     *  models/error nor leave `modelsLoading` wedged. */
    private fun cancelManualModelRefresh() {
        val job = manualModelRefreshJob ?: return
        manualModelRefreshJob = null
        if (job.isActive) {
            job.cancel()
            if (state.value.modelsLoading && modelRetryJob?.isActive != true) {
                state.update { it.copy(modelsLoading = false) }
            }
        }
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
                        scheduleModelRefreshRetry()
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

    /** Cold-start model fetch: the router HTTP listener may lag the
     *  server binder, so retry on a short quiet cadence before the
     *  caller falls back to the bounded background refresh. */
    suspend fun primeModels(): Result<List<ChatModelOption>> {
        var result = fetchModelOptions()
        for (delayMs in MODEL_COLD_START_RETRY_DELAYS_MS) {
            val options = result.getOrNull()
            if (result.isSuccess && !options.isNullOrEmpty()) break
            delay(delayMs)
            result = fetchModelOptions()
        }
        return result
    }

    fun refreshModels() {
        val snapshot = state.value
        if (snapshot.connecting || snapshot.modelsLoading) return
        // A manual refresh supersedes an active background retry; the
        // manual job owns modelsLoading from here on.
        modelRetryJob?.cancel()
        modelRetryJob = null
        val generation = modelGeneration
        state.update { it.copy(modelsLoading = true) }
        manualModelRefreshJob = scope.launch {
            val result = fetchModelOptions()
            if (generation != modelGeneration) return@launch
            result.fold(
                onSuccess = { options ->
                    if (generation == modelGeneration) applyModelOptions(options)
                },
                onFailure = { failure ->
                    DiagLog.e(
                        "decoder",
                        "request_failed",
                        "model list refresh failed: " +
                            (failure.message ?: "failed to load models"),
                    )
                    if (generation == modelGeneration) {
                        state.update {
                            it.copy(
                                modelsLoading = false,
                                error = failure.message ?: "failed to load models",
                            )
                        }
                    }
                },
            )
        }
    }

    fun applyModelOptions(options: List<ChatModelOption>) {
        var persistCustom = false
        var customThinking: String? = null
        state.update { current ->
            // CAS retries re-run this transform: reset attempt-local
            // outputs so a failed first pass can never leak persistence.
            persistCustom = false
            customThinking = null
            var next = withModelOptions(current, options)
            // Resolve a restored custom thinking level against the
            // landed model's ladder exactly once options arrive:
            // invalid values are dropped, mismatches reset to the
            // ladder preference, so the status bar and the send
            // path agree from the first frame.
            val landed = next.modelOptions.firstOrNull { it.modelId == next.model }
            val landedLevels = landed?.effectiveThinkingLevels().orEmpty()
            val custom = resolveRestoredCustomThinking(
                currentCustom = current.customThinkingLevel,
                currentThinking = next.thinkingLevel,
                landedLevels = landedLevels,
            )
            if (custom != null) {
                next = next.copy(
                    customThinkingLevel = custom.customThinkingLevel,
                    thinkingLevel = custom.thinkingLevel,
                )
                if (custom.persist) {
                    persistCustom = true
                    customThinking = custom.customThinkingLevel
                }
            }
            // The engine may have had no window for the last model
            // when it computed context (snapshot/live percent null);
            // now that the picker knows the selected model's window,
            // derive the percent locally instead of leaving the
            // status bar blank until the next reply lands.
            val catalogWindow = next.modelOptions
                .firstOrNull { it.modelId == next.model }
                ?.contextWindow
            if (catalogWindow != null) {
                next = next.copy(contextWindowTokens = catalogWindow)
            }
            if (next.contextPercent == null && next.contextUsedTokens > 0L) {
                val percent = resolvedContextPercent(null, next.contextUsedTokens, catalogWindow)
                if (percent != null) next.copy(contextPercent = percent) else next
            } else {
                next
            }
        }
        // Persist outside the state CAS transform (a retried update must
        // not launch duplicate writes).
        if (persistCustom) {
            val value = customThinking
            scope.launch { runtime.setCustomThinkingLevel(value) }
        }
    }

    /** Bounded background refetch of the model catalog, used when a
     *  single-shot fetch is expected to race router/catalog readiness
     *  (startup, router-start settle, manual router start): retries
     *  failures and empty successes with capped backoff until a
     *  non-empty list lands or attempts run out. Intermediate empty
     *  results never wipe the current selection; the terminal state
     *  (exhaustion with no models) surfaces like a one-shot failure.
     *  Fenced by [modelGeneration] (router lifecycle/disconnect, not
     *  provider-panel navigation) and cancelled by [invalidate]. */
    fun scheduleModelRefreshRetry() {
        if (!state.value.connected) return
        if (manualModelRefreshJob?.isActive == true) return
        modelRetryJob?.cancel()
        val generation = modelGeneration
        modelRetryJob = scope.launch {
            var lastFailure: Throwable? = null
            var attempt = 0
            while (attempt < MAX_MODEL_REFRESH_ATTEMPTS) {
                attempt++
                if (generation != modelGeneration) {
                    clearModelsLoading()
                    return@launch
                }
                state.update { it.copy(modelsLoading = true) }
                val result = fetchModelOptions()
                if (generation != modelGeneration) {
                    clearModelsLoading()
                    return@launch
                }
                val options = result.getOrNull()
                if (!options.isNullOrEmpty()) {
                    applyModelOptions(options)
                    return@launch
                }
                lastFailure = result.exceptionOrNull()
                if (attempt < MAX_MODEL_REFRESH_ATTEMPTS) {
                    delay(modelRefreshDelayMs(attempt))
                }
            }
            if (generation != modelGeneration) {
                clearModelsLoading()
                return@launch
            }
            surfaceModelRefreshFailure(lastFailure)
        }
    }

    private fun clearModelsLoading() {
        state.update { it.copy(modelsLoading = false) }
    }

    /** Reads the OpenCode key-presence flag without crashing the caller's
     *  coroutine when the runtime throws a non-cancellation error. */
    private suspend fun readOpenCodeKeyPresent(): Boolean? =
        try {
            runtime.openCodeKeyPresent()
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            null
        }

    private fun surfaceModelRefreshFailure(failure: Throwable?) {
        if (failure != null) {
            DiagLog.e(
                "decoder",
                "request_failed",
                "model list request failed after $MAX_MODEL_REFRESH_ATTEMPTS attempts: " +
                    (failure.message ?: "failed to load models"),
            )
        }
        if (state.value.models.isEmpty()) {
            if (failure != null) {
                state.update {
                    it.copy(
                        modelsLoading = false,
                        error = failure.message ?: "failed to load models",
                    )
                }
            } else {
                applyModelOptions(emptyList())
            }
        } else {
            state.update { it.copy(modelsLoading = false) }
        }
    }
}

private const val MAX_ROUTER_POLLS = 30
private const val ROUTER_POLL_INTERVAL_MS = 500L
private const val MAX_MODEL_REFRESH_ATTEMPTS = 12
private const val MODEL_REFRESH_BASE_DELAY_MS = 1_000L
private const val MODEL_REFRESH_MAX_DELAY_MS = 5_000L

@Suppress("MagicNumber")
private val MODEL_COLD_START_RETRY_DELAYS_MS = listOf(100L, 250L, 500L)

/** Short cold-start cadence for the first retries, then capped linear
 *  backoff between model-catalog retry attempts. */
internal fun modelRefreshDelayMs(attempt: Int): Long {
    val fast = MODEL_COLD_START_RETRY_DELAYS_MS.getOrNull(attempt.coerceAtLeast(1) - 1)
    val linearAttempt = (attempt - MODEL_COLD_START_RETRY_DELAYS_MS.size).coerceAtLeast(1)
    return fast ?: (MODEL_REFRESH_BASE_DELAY_MS * linearAttempt).coerceAtMost(MODEL_REFRESH_MAX_DELAY_MS)
}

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

/** Resolved custom-thinking state for [RouterSessionController.applyModelOptions].
 *  [persist] is true only when the landed ladder changed the value relative to
 *  both the normalized and stored custom level (one write, no churn). */
internal data class RestoredCustomThinking(
    val customThinkingLevel: String?,
    val thinkingLevel: String?,
    val persist: Boolean,
)

internal fun resolveRestoredCustomThinking(
    currentCustom: String?,
    currentThinking: String?,
    landedLevels: List<String>,
): RestoredCustomThinking? {
    val restoredCustom = normalizeCustomThinkingLevel(currentCustom)
    if (restoredCustom == currentCustom && restoredCustom == null) return null
    val resolvedCustom = when {
        restoredCustom == null -> null
        restoredCustom in landedLevels || landedLevels.isEmpty() -> restoredCustom
        "high" in landedLevels -> "high"
        else -> null
    }
    val persist = resolvedCustom != restoredCustom || restoredCustom != currentCustom
    return RestoredCustomThinking(
        customThinkingLevel = resolvedCustom,
        thinkingLevel = resolveCurrentThinkingLevel(currentThinking, resolvedCustom, landedLevels),
        persist = persist,
    )
}
