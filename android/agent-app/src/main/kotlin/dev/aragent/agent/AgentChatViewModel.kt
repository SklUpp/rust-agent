package dev.aragent.agent

import android.content.Context
import android.util.Log
import android.util.Base64
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.mutableStateOf
import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatAttachment
import dev.aragent.core.chatui.ChatModelCost
import dev.aragent.core.chatui.ChatModelOption
import dev.aragent.core.chatui.ChatStatusKind
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ToolRun
import dev.aragent.core.json.boolOrNull
import dev.aragent.core.json.doubleOrNull
import dev.aragent.core.json.longOrNull
import dev.aragent.core.json.objectOrNull
import dev.aragent.core.json.stringOrNull
import dev.aragent.core.routerui.RouterErrorCodes
import dev.aragent.core.routerui.RouterStatusParser
import dev.aragent.core.routerui.RouterStatusSnapshot
import dev.aragent.core.routerui.RouterUiState
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.cancel
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject

data class UiSession(
    val id: String,
    val createdAt: Long,
    val workspace: String = "",
    val title: String = "",
    val lastActivityAt: Long? = null,
    val fileSizeBytes: Long? = null,
    val messageCount: Long? = null,
    val model: String = "",
    val corrupt: Boolean = false,
)

data class UiApproval(
    val requestId: String,
    val tool: String,
    val summary: String,
    val callId: String = "",
    val args: String = "",
    /** Receipt wall-clock ms; 0 = unknown (waiting-age tag hidden). */
    val requestedAtMs: Long = 0L,
)

/** One selectable option in an `ask` question (engine `ask.requested`). */
data class UiAskOption(
    val label: String,
    val description: String = "",
    val preview: String = "",
)

/** One normalized `ask` question from the engine (mirrors domain AskQuestion). */
data class UiAskQuestion(
    val id: String,
    val question: String,
    val header: String = "",
    val options: List<UiAskOption> = emptyList(),
    val multi: Boolean = false,
    val recommended: Int? = null,
)

/** Pending interactive `ask` prompt awaiting the user's answer. */
data class UiAsk(
    val requestId: String,
    val callId: String = "",
    val questions: List<UiAskQuestion> = emptyList(),
    /** Receipt wall-clock ms; 0 = unknown (waiting-age tag hidden). */
    val requestedAtMs: Long = 0L,
    /** Turn ended cancelled/interrupted while this prompt was live:
     *  the sheet stays visible in its cancelled (red, disabled)
     *  state instead of vanishing silently. Cleared by the next
     *  ask/session reset like any other cleared ask. */
    val cancelled: Boolean = false,
)

/** One answer submitted for an `ask` prompt (selected labels and/or free text). */
data class UiAskAnswer(
    val id: String,
    val selectedOptions: List<String> = emptyList(),
    val customInput: String = "",
)

/** Typed chat phase replacing the former free-form status string. */
enum class UiPhase {
    Starting,
    Connecting,
    Ready,
    Thinking,
    Completed,
    Cancelled,
    Error,
    Disconnected,
}

data class UiSessionInfo(
    val workspace: String = "",
    val createdAt: Long? = null,
    val lastSeq: Long = -1L,
    val interruptedCalls: Int = 0,
    val interruptedTurns: Int = 0,
    val corrupt: Boolean = false,
)

/** Session counters folded by the engine into the snapshot; live events increment them. */
data class UiSessionStats(
    val turns: Long = 0,
    val userMessages: Long = 0,
    val assistantMessages: Long = 0,
    val toolResults: Long = 0,
    val toolErrors: Long = 0,
    val toolCalls: Long = 0,
    val tokensIn: Long? = null,
    val tokensOut: Long? = null,
    val cacheReadTokens: Long? = null,
    val cacheWriteTokens: Long? = null,
    val reasoningTokens: Long? = null,
    val totalTokens: Long? = null,
    val cost: Double? = null,
    val premiumRequests: Long? = null,
    val durationMs: Long? = null,
)

/** Per-turn summary folded by the engine into the snapshot (snapshot.turns). */
data class UiTurnSummary(
    val turnId: String,
    val status: String,
    val startedAt: Long? = null,
    val finishedAt: Long? = null,
    val tokensIn: Long? = null,
    val tokensOut: Long? = null,
    val cacheReadTokens: Long? = null,
    val cacheWriteTokens: Long? = null,
    val durationMs: Long? = null,
    val cost: Double? = null,
    val premiumRequests: Long? = null,
)

data class AgentChatUiState(
    val connecting: Boolean = true,
    val connected: Boolean = false,
    /** Set by user-initiated disconnect; cleared when a connection
     *  (re)establishes. Distinguishes Stopped from Unreachable. */
    val userStopped: Boolean = false,
    val sessionId: String? = null,
    val models: List<String> = emptyList(),
    val contextPercent: Int? = null,
    val sessionStats: UiSessionStats? = null,
    val turnSummaries: List<UiTurnSummary> = emptyList(),
    val modelProviders: Map<String, String> = emptyMap(),
    val modelDisplayNames: Map<String, String> = emptyMap(),
    /** Metadata-carrying picker options from the last models.list fetch. */
    val modelOptions: List<ChatModelOption> = emptyList(),
    val model: String = "",
    val modelsLoading: Boolean = false,
    val timeline: List<ChatTimelineItem> = emptyList(),
    val input: String = "",
    val running: Boolean = false,
    val approval: UiApproval? = null,
    /** All pending approvals in receipt order; [approval] is the head. */
    val pendingApprovals: List<UiApproval> = emptyList(),
    val approvalSubmitting: Boolean = false,
    /** Just-responded approval shown as a receipt face while the next
     *  head waits underneath; cleared ~1.2s after it is set. */
    val approvalReceipt: UiApproval? = null,
    val ask: UiAsk? = null,
    val askSubmitting: Boolean = false,
    val sessions: List<UiSession> = emptyList(),
    val sessionsLoading: Boolean = false,
    val sessionsOpen: Boolean = false,
    val sessionBusy: Boolean = false,
    val providerOpen: Boolean = false,
    val router: RouterUiState = RouterUiState(expectedPort = AGENT_ROUTER_PORT),
    val error: String? = null,
    val phase: UiPhase = UiPhase.Starting,
    val queuedPrompts: List<UiQueuedPrompt> = emptyList(),
    val sessionInfo: UiSessionInfo = UiSessionInfo(),
    val cancelling: Boolean = false,
    val pendingAttachments: List<UiAttachment> = emptyList(),
    /** Server-asked retry delay (`ApiError.retry_after_ms`) from the last
     *  failed turn, with its wall-clock deadline; null when absent. */
    val rateLimitRetryAfterMs: Long? = null,
    val rateLimitDeadlineMs: Long? = null,
)

/**
 * Maps VM state to the status-bar kind, in precedence order:
 * Paused (pending approval/ask) > Working (running/connecting) >
 * Stopped (user called `disconnect()` and not connected) >
 * Unreachable (`!connected` for any other reason — UiPhase.Disconnected/
 * Error paths clear `connected`) > Ready.
 */
internal fun chatStatusKindFor(state: AgentChatUiState): ChatStatusKind = when {
    state.approval != null || state.pendingApprovals.isNotEmpty() || state.ask != null ->
        ChatStatusKind.Paused
    state.running || state.connecting -> ChatStatusKind.Working
    state.userStopped && !state.connected -> ChatStatusKind.Stopped
    !state.connected -> ChatStatusKind.Unreachable
    else -> ChatStatusKind.Ready
}

/** A prompt accepted by the engine while a turn runs (steer) or behind a
 * pending follow-up, not yet journaled. Keyed by `prompt_id`; removed when
 * the live `user.message` journals it, when dropped via `queue.drop`, or
 * when a `queue.list` reconciliation after a cancelled finish no longer
 * lists it (abort-drop). */
data class UiQueuedPrompt(
    val promptId: String,
    val text: String,
    val turnId: String = "",
    val attachments: List<UiAttachment> = emptyList(),
)

/** One composer attachment before send (engine wire/journal mirror:
 *  `Attachment{kind, mime, name, data_base64}`, at most 4, at most
 *  2 MiB decoded each — enforced here for a clear VM error and again
 *  in the engine). Bytes live only in this state, never as a content
 *  URI, whose grant does not survive the picker round-trip. */
data class UiAttachment(
    val kind: String,
    val mime: String,
    val name: String = "",
    val dataBase64: String = "",
) {
    fun toChatAttachment(): ChatAttachment = ChatAttachment(kind, mime, name, dataBase64)
}

const val MAX_PENDING_ATTACHMENTS = 4
const val MAX_ATTACHMENT_BYTES = 2 * 1024 * 1024
private val SUPPORTED_IMAGE_MIMES = setOf("image/png", "image/jpeg", "image/webp", "image/gif")

/** Quoted durable event type values; a malformed poll payload carrying
 *  one of these looks durable (journaled) and triggers a resync. */
private val DURABLE_EVENT_TYPE_MARKERS = listOf(
    "\"assistant.message\"",
    "\"tool.result\"",
    "\"turn.finished\"",
    "\"user.message\"",
    "\"session.compacted\"",
)

class AgentChatViewModel(
    private val runtime: AgentRuntime,
) : ViewModel() {
    private val _state = MutableStateFlow(AgentChatUiState())
    val state: StateFlow<AgentChatUiState> = _state.asStateFlow()

    /** Shared wall-clock ticker (epoch ms) for running-tool pills,
     *  advanced by the poll loop while a turn runs and frozen when
     *  idle. Provided to composition as LocalTickerMs; pill leaves
     *  read it under derivedStateOf so only leaves recompose. */
    val tickerMs: MutableState<Long> = mutableStateOf(0L)

    private val runtimeScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var pollJob: Job? = null
    // Rewind suppression set/epoch/target + drain: see RewindController.
    private val rewindController = RewindController()
    private var connectJob: Job? = null
    private var routerPollJob: Job? = null
    private var routerRefreshJob: Job? = null
    private var routerRefreshToken = 0
    private var routerGeneration = 0
    private var currentAssistantMessageId: String? = null
    private var sessionsRequestGeneration = 0L
    private val knownToolCalls = mutableMapOf<String, ToolCallInfo>()
    /** Pre-id `tool.arguments_delta` fragments buffered by
     *  `turn_id|attempt|slot` until the provider identity resolves;
     *  dropped when the call binds or the turn finishes. */
    private val pendingPartialArgs = mutableMapOf<String, String>()
    // Per-session composer drafts: see DraftStore.
    private val draftStore = DraftStore()
    // Approval/ask pending-state + respond round-trips: see AskCoordinator.
    private val askCoordinator = AskCoordinator(
        state = _state,
        scope = viewModelScope,
        sendRequest = { method, params -> sendRequest(method, params) },
        responseError = { response -> responseError(response) },
        responseErrorCode = { response -> responseErrorCode(response) },
        toolArgs = { callId -> knownToolCalls[callId]?.args.orEmpty() },
        onApprovalResolved = { showApprovalReceipt(it) },
    )

    private fun saveCurrentDraft() = draftStore.saveCurrent(_state.value)

    private fun savedDraft(sessionId: String): Pair<String, List<UiAttachment>> =
        draftStore.saved(sessionId)
    private var foreground = false
    private val pollWake = Channel<Unit>(Channel.CONFLATED)
    private var activeTurnStarted = false
    private var lastReplayedSessionId: String? = null
    private var lastReplayedSeq: Long = -1L

    /** Session owing a resync after a `bridge.overflow` marker arrived while
     *  busy; cleared on successful resync, session change, or disconnect. */
    private var pendingOverflowResyncSessionId: String? = null
    private var lastLivePollEventMs: Long = 0L
    private var lastOverflowProbeMs: Long = 0L

    /** turn.prompt/steer/turn.cancel RPCs in flight (main-confined, like
     *  the other VM fields); the stale-running probe must not race them. */
    private var inFlightTurnRpcs = 0
    private val messageSeqById = mutableMapOf<String, Long>()

    @Volatile
    private var cachedManagementSecret: String? = null

    init {
        (runtime as? AndroidAgentRuntime)?.onRouterStartSettled = {
            viewModelScope.launch {
                refreshRouterStatus()
                fetchModelOptions().fold(
                    onSuccess = { options -> applyModelOptions(options) },
                    onFailure = { /* status poll/manual refresh surface it */ },
                )
            }
        }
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

    fun openProviders() {
        val snapshot = _state.value
        if (snapshot.connecting || !snapshot.connected || snapshot.running || snapshot.sessionBusy) return
        routerPollJob?.cancel()
        routerPollJob = null
        cancelRouterRefresh()
        routerGeneration++
        _state.update {
            it.copy(
                providerOpen = true,
                router = RouterUiState(expectedPort = AGENT_ROUTER_PORT, openCodeKeyPresent = runtime.openCodeKeyPresent()),
            )
        }
        refreshRouterStatus()
    }

    fun closeProviders() {
        routerGeneration++
        routerPollJob?.cancel()
        routerPollJob = null
        cancelRouterRefresh()
        _state.update { it.copy(providerOpen = false) }
    }

    fun providerManagementSecret(): String {
        return runtime.managementSecret().also { cachedManagementSecret = it }
    }

    fun saveOpenCodeKey(value: String) {
        runtime.setOpenCodeKey(value)
        _state.update {
            it.copy(router = it.router.copy(openCodeKeyPresent = runtime.openCodeKeyPresent()))
        }
        // Go side compares the env-key fingerprint with the running
        // instance's (router.go startRouterPayload) and restarts on
        // mismatch, so re-running start here applies the new key now
        // instead of waiting for a manual restart.
        if (_state.value.router.running) startRouter()
    }

    fun clearOpenCodeKey() {
        runtime.setOpenCodeKey("")
        _state.update {
            it.copy(router = it.router.copy(openCodeKeyPresent = false))
        }
    }

    fun refreshRouterStatus() {
        routerRefreshJob?.cancel()
        routerRefreshJob = null
        val generation = routerGeneration
        val refreshToken = ++routerRefreshToken
        routerRefreshJob = viewModelScope.launch {
            val raw = runtime.routerStatus().getOrNull()
            val snapshot = raw?.let(::parseRouterSnapshot)
            if (refreshToken != routerRefreshToken || generation != routerGeneration) return@launch
            if (!_state.value.providerOpen) return@launch
            if (snapshot == null) {
                _state.update { state ->
                    if (
                        refreshToken != routerRefreshToken ||
                        generation != routerGeneration ||
                        !state.providerOpen
                    ) {
                        state
                    } else {
                        state.copy(
                            router = state.router.copy(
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
        if (_state.value.router.busy) return
        routerPollJob?.cancel()
        routerPollJob = null
        cancelRouterRefresh()
        val generation = ++routerGeneration
        _state.update { it.copy(router = it.router.copy(busy = true, error = null)) }
        viewModelScope.launch {
            runtime.startRouter()
                .onSuccess { raw ->
                    if (generation != routerGeneration) return@launch
                    cancelRouterRefresh()
                    parseRouterSnapshot(raw)?.let(::applyRouterSnapshot)
                    val router = _state.value.router
                    if (router.status == "running" && router.baseUrl != null) {
                        _state.update { it.copy(router = it.router.copy(busy = false)) }
                    } else {
                        pollRouterUntilRunning(generation)
                    }
                }
                .onFailure {
                    if (generation != routerGeneration) return@launch
                    cancelRouterRefresh()
                    _state.update {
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
        _state.update { it.copy(router = it.router.copy(busy = true)) }
        viewModelScope.launch {
            runtime.stopRouter()
                .onSuccess { resultCode ->
                    if (generation != routerGeneration) return@launch
                    cancelRouterRefresh()
                    if (resultCode == 0) {
                        _state.update { it.copy(router = it.router.copy(busy = false)) }
                        refreshRouterStatus()
                    } else {
                        _state.update {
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
                    _state.update {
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
        _state.update { it.copy(router = it.router.copy(error = null)) }
    }

    private fun pollRouterUntilRunning(generation: Int) {
        routerPollJob?.cancel()
        routerPollJob = viewModelScope.launch {
            repeat(MAX_ROUTER_POLLS) {
                delay(ROUTER_POLL_INTERVAL_MS)
                if (generation != routerGeneration) return@launch
                val raw = runtime.routerStatus().getOrElse {
                    if (generation == routerGeneration) {
                        cancelRouterRefresh()
                        _state.update {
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
                    val router = _state.value.router
                    if (router.status == "running" && router.baseUrl != null) {
                        cancelRouterRefresh()
                        _state.update { it.copy(router = it.router.copy(busy = false)) }
                        return@launch
                    }
                }
            }
            if (generation == routerGeneration) {
                cancelRouterRefresh()
                _state.update {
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

    private fun parseRouterSnapshot(raw: String): RouterStatusSnapshot? = runCatching {
        RouterStatusParser.parse(
            Json.parseToJsonElement(raw),
            AGENT_ROUTER_PORT,
        )
    }.getOrNull()

    private fun applyRouterSnapshot(snapshot: RouterStatusSnapshot) {
        _state.update { current -> mergeRouterSnapshot(current, snapshot) }
    }

    private fun applyRefreshedRouterSnapshot(
        snapshot: RouterStatusSnapshot,
        generation: Int,
        refreshToken: Int,
    ) {
        _state.update { current ->
            if (
                refreshToken != routerRefreshToken ||
                generation != routerGeneration ||
                !current.providerOpen
            ) {
                current
            } else {
                mergeRouterSnapshot(current, snapshot)
            }
        }
    }

    private fun mergeRouterSnapshot(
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

    fun refreshSessions() {
        if (_state.value.connecting) return
        viewModelScope.launch { fetchSessions() }
    }

    fun refreshModels() {
        val snapshot = _state.value
        if (snapshot.connecting || snapshot.modelsLoading) return
        _state.update { it.copy(modelsLoading = true) }
        viewModelScope.launch {
            fetchModelOptions().fold(
                onSuccess = { options -> applyModelOptions(options) },
                onFailure = { failure ->
                    _state.update {
                        it.copy(
                            modelsLoading = false,
                            error = failure.message ?: "failed to load models",
                        )
                    }
                },
            )
        }
    }

    private fun applyModels(models: List<String>) {
        applyModelOptions(
            models.map { id ->
                ChatModelOption(
                    provider = _state.value.modelProviders[id].orEmpty(),
                    modelId = id,
                    displayName = _state.value.modelDisplayNames[id].orEmpty(),
                )
            },
        )
    }

    private fun applyModelOptions(options: List<ChatModelOption>) {
        val sorted = options.sortedWith { x, y -> naturalModelCompare(x.modelId, y.modelId) }
        val models = sorted.map { it.modelId }
        _state.update { state ->
            val selected = if (sorted.isEmpty()) {
                ""
            } else {
                sorted.firstOrNull { it.modelId == state.model }?.modelId ?: sorted.first().modelId
            }
            state.copy(
                models = models,
                modelOptions = sorted,
                model = selected,
                modelsLoading = false,
                error = when {
                    models.isEmpty() -> NO_MODELS_ERROR
                    state.models.isEmpty() -> null
                    else -> state.error
                },
            )
        }
    }

    fun setForeground(active: Boolean) {
        val wasForeground = foreground
        foreground = active
        if (active && !wasForeground) {
            pollWake.trySend(Unit)
        } else if (!active) {
            askCoordinator.invalidateAsk()
            _state.update { it.copy(approval = null, pendingApprovals = emptyList(), approvalReceipt = null, approvalSubmitting = false, ask = null, askSubmitting = false) }
        }
        viewModelScope.launch { runtime.setForeground(active) }
    }

    fun disconnect() {
        saveCurrentDraft()
        pendingPartialArgs.clear()
        pendingOverflowResyncSessionId = null
        activeTurnStarted = false
        currentAssistantMessageId = null
        resetReplayWatermark()
        // An in-flight ask response must not resurrect the prompt into
        // the disconnected state after an explicit disconnect (review).
        askCoordinator.invalidateAsk()
        _state.update {
            it.copy(
                running = false,
                connected = false,
                connecting = false,
                userStopped = true,
                cancelling = false,
                sessionInfo = it.sessionInfo.copy(
                    lastSeq = -1L,
                    interruptedCalls = 0,
                    interruptedTurns = 0,
                ),
            )
        }
        routerGeneration++
        pollJob?.cancel()
        pollJob = null
        routerPollJob?.cancel()
        routerPollJob = null
        cancelRouterRefresh()
        runtimeScope.launch { runtime.close() }
    }

    override fun onCleared() {
        activeTurnStarted = false
        pendingOverflowResyncSessionId = null
        currentAssistantMessageId = null
        resetReplayWatermark()
        _state.update {
            it.copy(
                running = false,
                cancelling = false,
                sessionInfo = UiSessionInfo(),
            )
        }
        (runtime as? AndroidAgentRuntime)?.onRouterStartSettled = null
        routerGeneration++
        pollJob?.cancel()
        pollJob = null
        routerPollJob?.cancel()
        routerPollJob = null
        cancelRouterRefresh()
        runtimeScope.launch(NonCancellable) { runtime.close() }
        runtimeScope.cancel()
        super.onCleared()
    }

    fun updateInput(text: String) {
        _state.update { it.copy(input = text) }
    }

    /** Stage one picked image (bytes already read by the caller on IO).
     *  Rejections surface as a clear VM error and stage nothing. */
    suspend fun addPendingAttachment(name: String, mime: String, bytes: ByteArray) {
        val cleanMime = mime.trim().lowercase()
        val error = when {
            cleanMime !in SUPPORTED_IMAGE_MIMES ->
                "unsupported image type '$mime': use PNG, JPEG, WebP or GIF"
            bytes.isEmpty() -> "selected image is empty"
            bytes.size > MAX_ATTACHMENT_BYTES ->
                "image is ${bytes.size / 1024} KiB; the limit is ${MAX_ATTACHMENT_BYTES / 1024} KiB per attachment"
            _state.value.pendingAttachments.size >= MAX_PENDING_ATTACHMENTS ->
                "at most $MAX_PENDING_ATTACHMENTS attachments per message"
            else -> null
        }
        if (error != null) {
            _state.update { it.copy(error = error) }
            return
        }
        val dataBase64 = withContext(Dispatchers.Default) {
            Base64.encodeToString(bytes, Base64.NO_WRAP)
        }
        val attachment = UiAttachment(
            kind = "image",
            mime = cleanMime,
            name = name.trim().take(255),
            dataBase64 = dataBase64,
        )
        _state.update { state ->
            if (state.pendingAttachments.size >= MAX_PENDING_ATTACHMENTS) {
                state.copy(error = "at most $MAX_PENDING_ATTACHMENTS attachments per message")
            } else {
                state.copy(
                    pendingAttachments = state.pendingAttachments + attachment,
                    error = null,
                )
            }
        }
    }

    fun removePendingAttachment(index: Int) {
        _state.update { state ->
            if (index !in state.pendingAttachments.indices) {
                state
            } else {
                state.copy(
                    pendingAttachments = state.pendingAttachments.filterIndexed { i, _ -> i != index },
                )
            }
        }
    }

    fun reportAttachmentError(message: String) {
        _state.update { it.copy(error = message) }
    }

    fun dismissError() {
        _state.update {
            it.copy(error = null, rateLimitRetryAfterMs = null, rateLimitDeadlineMs = null)
        }
    }

    fun dismissRateLimit() {
        _state.update {
            it.copy(rateLimitRetryAfterMs = null, rateLimitDeadlineMs = null)
        }
    }

    fun selectModel(model: String) {
        val selected = model.trim()
        if (selected.isEmpty()) return
        _state.update { it.copy(model = selected) }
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

    fun renameSession(sessionId: String, title: String) {
        val trimmed = title.trim()
        if (sessionId.isBlank() || trimmed.isEmpty()) return
        val snapshot = _state.value
        if (snapshot.connecting || snapshot.sessionBusy) return
        _state.update { it.copy(sessionBusy = true) }
        viewModelScope.launch {
            try {
                renameSessionInternal(sessionId, trimmed)
            } finally {
                _state.update { it.copy(sessionBusy = false) }
            }
        }
    }

    private suspend fun renameSessionInternal(sessionId: String, title: String) {
        val response = sendRequest(
            "session.rename",
            Json.encodeToJsonElement(SessionRenameParams(sessionId = sessionId, title = title)).jsonObject,
        )
        if (response.boolOrNull("ok") == true) {
            // Backend persisted the rename and session.list is authoritative:
            // show the title right away, then refresh the list from the backend.
            // No local fallback: the engine shipping with this APK implements
            // session.rename, so any error (e.g. empty title validation) is a
            // real error surfaced in state.error (user decision 2026-12-22).
            _state.update { state ->
                state.copy(
                    sessions = state.sessions.map { session ->
                        if (session.id == sessionId) session.copy(title = title) else session
                    },
                )
            }
            // A queued mid-turn rename is not durable yet: refreshing the
            // list now would revert the optimistic title until the live
            // session.renamed event (turn end) re-applies it.
            if (!_state.value.running) fetchSessions()
            return
        }
        _state.update { it.copy(error = responseError(response)) }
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
            Json.encodeToJsonElement(SessionOpenParams(sessionId = id)).jsonObject,
        )
        if (response.boolOrNull("ok") != true) {
            // Corrupt (unrecoverable header): backend message is banner-ready;
            // flag the row corrupt so the badge shows without a refresh.
            // Salvageable corrupt sessions never reach here: they open
            // read-only with corrupt=true and show CorruptBanner.
            val code = responseErrorCode(response)
            _state.update { state ->
                state.copy(
                    error = responseError(response),
                    sessions = if (code == "Corrupt") {
                        state.sessions.map { session ->
                            if (session.id == id) session.copy(corrupt = true) else session
                        }
                    } else {
                        state.sessions
                    },
                )
            }
            if (code == "NotFound") {
                fetchSessions()
            }
            return
        }
        val session = response.objectOrNull("result")?.objectOrNull("session")
        val header = parseSessionHeader(session)
        if (session == null || header == null) {
            _state.update { it.copy(error = "session.open returned no session") }
            return
        }
        val interrupted = (session["interrupted_calls"] as? JsonArray)?.mapNotNull {
            (it as? JsonPrimitive)?.contentOrNull
        }.orEmpty()
        val interruptedTurns = (session["interrupted_turns"] as? JsonArray)?.mapNotNull {
            (it as? JsonPrimitive)?.contentOrNull
        }.orEmpty()
        val timelineItems = (session["timeline"] as? JsonArray)
            ?.mapNotNull { it as? JsonObject }
        val replay = timelineItems?.let {
            mapTimelineItems(
                it,
                interruptedTurns,
                session.longOrNull("last_seq"),
                session.longOrNull("last_event_ts"),
            )
        }
            ?: replayTimeline(emptyList(), interrupted, interruptedTurns)
        saveCurrentDraft()
        pendingPartialArgs.clear()
        runtime.setLastOpenedSessionId(header.id)
        val restoredModel = session.stringOrNull("last_model")?.takeIf { it.isNotBlank() }
        val draftForOpen = savedDraft(header.id)
        activeTurnStarted = false
        currentAssistantMessageId = null
        knownToolCalls.clear()
        resetReplayWatermark(header.id, replay.maxSeq)
        // A fresh open (manual switch or overflow resync) reloads the
        // timeline, superseding any pending overflow mark.
        pendingOverflowResyncSessionId = null
        askCoordinator.invalidateAsk()
        _state.update {
            it.copy(
                sessionId = header.id,
                model = restoredModel ?: it.model,
                input = draftForOpen.first,
                pendingAttachments = draftForOpen.second,
                timeline = replay.timeline,
                queuedPrompts = emptyList(),
                approval = null,
                pendingApprovals = emptyList(),
                approvalReceipt = null,
                approvalSubmitting = false,
                ask = null,
                askSubmitting = false,
                running = false,
                cancelling = false,
                sessionsOpen = false,
                sessionInfo = UiSessionInfo(
                    workspace = header.workspace,
                    createdAt = header.createdAt,
                    lastSeq = replay.maxSeq,
                    interruptedCalls = interrupted.size,
                    interruptedTurns = interruptedTurns.size,
                    corrupt = session.boolOrNull("corrupt") == true,
                ),
                error = null,
                rateLimitRetryAfterMs = null,
                rateLimitDeadlineMs = null,
                contextPercent = session.objectOrNull("context")?.longOrNull("percent")?.toInt(),
                sessionStats = session.objectOrNull("stats")?.let { stats ->
                    UiSessionStats(
                        turns = stats.longOrNull("turns") ?: 0L,
                        userMessages = stats.longOrNull("user_messages") ?: 0L,
                        assistantMessages = stats.longOrNull("assistant_messages") ?: 0L,
                        toolResults = stats.longOrNull("tool_results") ?: 0L,
                        toolErrors = stats.longOrNull("tool_errors") ?: 0L,
                        toolCalls = stats.longOrNull("tool_calls") ?: 0L,
                        tokensIn = stats.longOrNull("tokens_in"),
                        tokensOut = stats.longOrNull("tokens_out"),
                        cacheReadTokens = stats.longOrNull("cache_read_tokens"),
                        cacheWriteTokens = stats.longOrNull("cache_write_tokens"),
                        reasoningTokens = stats.longOrNull("reasoning_tokens"),
                        totalTokens = stats.longOrNull("total_tokens"),
                        cost = stats.doubleOrNull("cost"),
                        premiumRequests = stats.longOrNull("premium_requests"),
                        durationMs = stats.longOrNull("duration_ms"),
                    )
                },
                turnSummaries = (session["turns"] as? JsonArray)?.mapNotNull { elem ->
                    val s = elem as? JsonObject ?: return@mapNotNull null
                    val usage = s.objectOrNull("usage")
                    UiTurnSummary(
                        turnId = s.stringOrNull("turn_id").orEmpty(),
                        status = s.stringOrNull("status").orEmpty(),
                        startedAt = s.longOrNull("started_at"),
                        finishedAt = s.longOrNull("finished_at"),
                        tokensIn = usage?.longOrNull("input_tokens"),
                        tokensOut = usage?.longOrNull("output_tokens"),
                        cacheReadTokens = usage?.longOrNull("cache_read_tokens"),
                        cacheWriteTokens = usage?.longOrNull("cache_write_tokens"),
                        durationMs = usage?.longOrNull("duration_ms"),
                        cost = usage?.doubleOrNull("cost"),
                        premiumRequests = usage?.longOrNull("premium_requests"),
                    )
                }.orEmpty(),
                phase = UiPhase.Ready,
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
            Json.encodeToJsonElement(SessionDeleteParams(sessionId = id)).jsonObject,
        )
        if (response.boolOrNull("ok") != true) {
            _state.update { it.copy(error = responseError(response)) }
            if (responseErrorCode(response) == "NotFound") {
                if (_state.value.sessionId == id) {
                    resetActiveSession()
                    createSession()
                } else {
                    fetchSessions()
                }
                draftStore.remove(id)
            }
            return
        }
        if (_state.value.sessionId == id) {
            resetActiveSession()
            createSession()
        } else {
            fetchSessions()
        }
        draftStore.remove(id)
    }

    /**
     * Forks [sessionId] on the backend and opens the new session through the
     * regular open flow. [atSeq] limits the copy to journal entries with
     * seq <= atSeq; null copies the whole journal. [onFailure] runs when the
     * fork cannot be performed (busy or a backend error) so the
     * UI can surface a snackbar.
     */
    fun forkFromMessage(sessionId: String, atSeq: Long?, onFailure: () -> Unit = {}) {
        val snapshot = _state.value
        if (
            sessionId.isBlank() ||
            snapshot.connecting ||
            snapshot.sessionBusy ||
            !snapshot.connected
        ) {
            onFailure()
            return
        }
        _state.update { it.copy(sessionBusy = true) }
        viewModelScope.launch {
            try {
                val response = sendRequest(
                    "session.fork",
                    Json.encodeToJsonElement(SessionForkParams(sessionId = sessionId, atSeq = atSeq)).jsonObject,
                )
                if (response.boolOrNull("ok") != true) {
                    onFailure()
                    return@launch
                }
                val header = parseSessionHeader(
                    response.objectOrNull("result")?.objectOrNull("session"),
                )
                val newSessionId = header?.id?.takeIf { it.isNotBlank() }
                if (newSessionId == null) {
                    onFailure()
                    return@launch
                }
                openSessionInternal(newSessionId)
            } finally {
                _state.update { it.copy(sessionBusy = false) }
            }
        }
    }

    /**
     * Forks the active session at [message]. The journal seq rides on the
     * model (`ChatMessage.seq`, populated during replay and on live
     * assistant.message finalization); the side map remains a fallback for
     * messages created without one (turn notices, optimistic user messages
     * whose seq arrives with the `turn.prompt` response). Messages without
     * a known seq fail via [onFailure] instead of forking the whole journal.
     */
    fun forkFromMessage(message: ChatMessage, onFailure: () -> Unit = {}) {
        val sessionId = _state.value.sessionId?.takeIf { it.isNotBlank() }
        if (sessionId == null) {
            onFailure()
            return
        }
        val seq = message.seq ?: messageSeqById[message.id]
        if (seq == null) {
            onFailure()
            return
        }
        forkFromMessage(sessionId, seq, onFailure)
    }

    /**
     * Rewinds [sessionId] in place to just before the user message at
     * [atSeq] (exclusive): the engine cancels any running turn first
     * (abort-drop), truncates the journal, and returns the rewound text.
     * On success the snapshot is reloaded through the regular open flow
     * (authoritative timeline + replay watermark reset for the reused
     * seqs) and [fallbackText] — or the engine-returned text — becomes
     * the composer draft. Unlike fork, a running turn does not block:
     * the engine cancels it. [onFailure] runs when the rewind cannot be
     * performed (busy, corrupt, or a backend error).
     */
    fun rewindFromMessage(
        sessionId: String,
        atSeq: Long,
        fallbackText: String,
        onFailure: () -> Unit = {},
    ) {
        val snapshot = _state.value
        if (
            sessionId.isBlank() ||
            snapshot.connecting ||
            snapshot.sessionBusy ||
            !snapshot.connected ||
            snapshot.sessionInfo.corrupt
        ) {
            onFailure()
            return
        }
        val inputAtStart = snapshot.input
        val attachmentsAtStart = snapshot.pendingAttachments.toList()
        _state.update { it.copy(sessionBusy = true) }
        rewindController.begin(sessionId)
        viewModelScope.launch {
            var rewound = false
            try {
                val response = sendRequest(
                    "session.rewind",
                    Json.encodeToJsonElement(SessionRewindParams(sessionId = sessionId, seq = atSeq)).jsonObject,
                )
                if (response.boolOrNull("ok") != true) {
                    onFailure()
                    return@launch
                }
                rewound = true
                val text = response.objectOrNull("result")?.stringOrNull("text")
                    ?.takeIf { it.isNotEmpty() }
                    ?: fallbackText
                openSessionInternal(sessionId)
                _state.update { state ->
                    if (state.sessionId == sessionId) {
                        state.copy(
                            input = if (
                                state.input == inputAtStart &&
                                    state.pendingAttachments == attachmentsAtStart
                            ) text else state.input,
                            running = false,
                            cancelling = false,
                        )
                    } else {
                        state
                    }
                }
            } finally {
                // Stale live events from the cancelled turn may still
                // sit in the bridge queue; suppression drops them in
                // applyEvent while set. Drain-until-empty discards the
                // buffered batch, then unsuppress. On failure the
                // suppressed window may have dropped legit events, so
                // resync from a fresh snapshot before unsuppressing.
                if (!rewound) runCatching { openSessionInternal(sessionId) }
                runCatching { rewindController.drain(runtime) }
                rewindController.end(sessionId)
                _state.update { it.copy(sessionBusy = false) }
            }
        }
    }

    /**
     * Rewinds the active session at [message] (user messages only; the
     * menu hides rewind elsewhere). Seq resolution mirrors
     * [forkFromMessage]: message seq first, side map as fallback;
     * messages without a known seq fail via [onFailure].
     */
    fun rewindFromMessage(message: ChatMessage, onFailure: () -> Unit = {}) {
        val sessionId = _state.value.sessionId?.takeIf { it.isNotBlank() }
        if (sessionId == null || message.role != "user") {
            onFailure()
            return
        }
        val seq = message.seq ?: messageSeqById[message.id]
        if (seq == null) {
            onFailure()
            return
        }
        rewindFromMessage(sessionId, seq, message.text, onFailure)
    }

    private fun resetActiveSession() {
        saveCurrentDraft()
        pendingPartialArgs.clear()
        pendingOverflowResyncSessionId = null
        activeTurnStarted = false
        currentAssistantMessageId = null
        knownToolCalls.clear()
        messageSeqById.clear()
        resetReplayWatermark()
        askCoordinator.invalidateAsk()
        _state.update {
            it.copy(
                sessionId = null,
                timeline = emptyList(),
                queuedPrompts = emptyList(),
                approval = null,
                pendingApprovals = emptyList(),
                approvalReceipt = null,
                approvalSubmitting = false,
                ask = null,
                askSubmitting = false,
                running = false,
                cancelling = false,
                sessionInfo = UiSessionInfo(),
                error = null,
                rateLimitRetryAfterMs = null,
                rateLimitDeadlineMs = null,
                phase = UiPhase.Ready,
                contextPercent = null,
                sessionStats = null,
                turnSummaries = emptyList(),
                input = "",
                pendingAttachments = emptyList(),
            )
        }
    }

    private suspend fun fetchSessions() {
        val generation = ++sessionsRequestGeneration
        _state.update { it.copy(sessionsLoading = true) }
        try {
            val response = sendRequest("session.list", buildJsonObject {})
            if (generation != sessionsRequestGeneration) return
            if (response.boolOrNull("ok") != true) {
                _state.update { it.copy(error = responseError(response)) }
                return
            }
            val sessions = runCatching {
                (response.objectOrNull("result")?.get("sessions") as? JsonArray)
                    ?.mapNotNull { element ->
                        val obj = element as? JsonObject ?: return@mapNotNull null
                        val id = obj.stringOrNull("id")
                        if (id.isNullOrBlank()) {
                            null
                        } else {
                            UiSession(
                                id = id,
                                createdAt = obj.longOrNull("created_at") ?: 0L,
                                workspace = obj.stringOrNull("workspace").orEmpty(),
                                title = obj.stringOrNull("title").orEmpty(),
                                lastActivityAt = obj.longOrNull("last_activity_at"),
                                fileSizeBytes = obj.longOrNull("file_size_bytes"),
                                messageCount = obj.longOrNull("message_count"),
                                model = obj.stringOrNull("model").orEmpty(),
                                corrupt = obj.boolOrNull("corrupt") == true,
                            )
                        }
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

    private data class ReplayTimelineResult(
        val timeline: List<ChatTimelineItem>,
        val maxSeq: Long,
    )

    private fun replayTimeline(
        events: List<JsonObject>,
        interruptedCalls: List<String>,
        interruptedTurns: List<String> = emptyList(),
    ): ReplayTimelineResult {
        var entries: List<ChatTimelineItem> = emptyList()
        var maxSeq = -1L
        var lastEventTs: Long? = null
        // Fork-from-message resolves journal seqs from this map; replay rebuilds it.
        messageSeqById.clear()
        val toolNames = mutableMapOf<String, String>()
        val toolArgs = mutableMapOf<String, String>()
        // Journal has no durable `tool.started`; the assistant.message ts
        // that carries the call is the best available start instant.
        val toolCallTs = mutableMapOf<String, Long>()
        val seenToolResults = mutableSetOf<String>()
        events.forEachIndexed { index, event ->
            val eventSeq = event.longOrNull("seq")
            if (eventSeq != null && eventSeq > maxSeq) maxSeq = eventSeq
            val type = event.stringOrNull("type") ?: return@forEachIndexed
            val data = event.objectOrNull("data")
            val seq = eventSeq?.toString() ?: index.toString()
            val eventTs = eventTimestamp(event)
            if (eventTs != null) lastEventTs = eventTs
            when (type) {
                "user.message" -> {
                    val text = data?.stringOrNull("text").orEmpty()
                    entries = entries + ChatTimelineItem.Message(
                        ChatMessage(
                            id = "event-$seq-$index",
                            role = "user",
                            text = text,
                            createdAt = eventTs ?: lastEventTs ?: nowMs(),
                            seq = eventSeq,
                            turnId = event.stringOrNull("turn_id").orEmpty(),
                            attachments = parseAttachments(data?.get("attachments"))
                                .map { it.toChatAttachment() },
                        ),
                    )
                    if (eventSeq != null) messageSeqById["event-$seq-$index"] = eventSeq
                }
                "assistant.message" -> {
                    val text = data?.stringOrNull("text").orEmpty()
                    val reasoning = data?.stringOrNull("reasoning").orEmpty()
                    val usage = parseAssistantUsage(data?.get("usage"))
                    if (text.isNotEmpty() || reasoning.isNotEmpty()) {
                        entries = entries + ChatTimelineItem.Message(
                            ChatMessage(
                                id = "event-$seq-$index",
                                role = "assistant",
                                text = text,
                                thinking = reasoning,
                                tokensIn = usage?.inputTokens,
                                tokensOut = usage?.outputTokens,
                                cacheRead = usage?.cacheReadTokens,
                                cacheWrite = usage?.cacheWriteTokens,
                                ttftMs = usage?.ttftMs,
                                durationMs = usage?.durationMs,
                                model = data?.stringOrNull("model")?.takeIf { it.isNotBlank() },
                                cost = usage?.cost,
                                premiumRequests = usage?.premiumRequests,
                                createdAt = eventTs ?: nowMs(),
                                seq = eventSeq,
                                turnId = event.stringOrNull("turn_id").orEmpty(),
                            ),
                        )
                        if (eventSeq != null) messageSeqById["event-$seq-$index"] = eventSeq
                    }
                    parseToolCalls(data?.get("tool_calls")).forEach { (callId, info) ->
                        toolNames[callId] = info.name
                        if (info.args.isNotBlank()) toolArgs[callId] = info.args
                        eventTs?.let { toolCallTs[callId] = it }
                    }
                }
                "tool.result" -> {
                    val toolData = event.objectOrNull("data") ?: return@forEachIndexed
                    val callId = toolData.stringOrNull("call_id")?.takeIf { it.isNotBlank() }
                        ?: return@forEachIndexed
                    seenToolResults += callId
                    val ok = toolData.boolOrNull("ok") == true
                    val truncated = toolData.boolOrNull("truncated") == true
                    val editContextBefore = toolData.stringOrNull("edit_context_before").orEmpty()
                    val editContextAfter = toolData.stringOrNull("edit_context_after").orEmpty()
                    val detailsJson = toolData.objectOrNull("details")?.toString().orEmpty()
                    val content = toolData.stringOrNull("content")
                    val error = toolData.objectOrNull("error")
                    val errorCode = error?.stringOrNull("code").orEmpty()
                    val text = toolResultText(ok, content, error)
                    val name = toolNames[callId]?.takeIf { it.isNotBlank() } ?: "tool"
                    val args = toolArgs[callId].orEmpty()
                    val existingCreatedAt = entries
                        .filterIsInstance<ChatTimelineItem.Tool>()
                        .firstOrNull { it.tool.id == callId }
                        ?.tool
                        ?.createdAt
                    val createdAt = eventTs ?: existingCreatedAt ?: nowMs()
                    val tool = ToolRun(
                        id = callId,
                        name = name,
                        args = args,
                        argsSummary = toolArgsSummary(args, name),
                        output = text,
                        running = false,
                        isError = !ok,
                        truncated = truncated,
                        createdAt = createdAt,
                        startedAt = toolCallTs[callId] ?: existingCreatedAt,
                        finishedAt = createdAt,
                        editContextBefore = editContextBefore,
                        editContextAfter = editContextAfter,
                        detailsJson = detailsJson,
                        errorCode = errorCode,
                    )
                    entries = upsertTool(entries, tool)
                }
                "turn.finished" -> {
                    val status = data?.stringOrNull("status") ?: "completed"
                    val error = data?.objectOrNull("error")
                    val reason = data?.stringOrNull("reason")
                    val notice = turnNotice(
                        status = status,
                        error = error,
                        reason = reason,
                        id = "event-$seq-$index",
                        createdAt = eventTs ?: lastEventTs ?: nowMs(),
                    )
                    if (notice != null) {
                        entries = entries + ChatTimelineItem.Message(notice)
                        if (eventSeq != null) messageSeqById[notice.id] = eventSeq
                    }
                }
                "session.renamed" -> {
                    // Durable rename: no timeline entry (mirrors the Rust
                    // history fold); the title comes from the session
                    // snapshot/list, refreshed by renameSessionInternal.
                }
                "session.compacted" -> {
                    val id = "event-$seq-$index"
                    val note = compactionNote(
                        tokensBefore = event.longOrNull("tokens_before"),
                        tokensAfter = event.longOrNull("tokens_after"),
                        id = id,
                        createdAt = eventTs ?: lastEventTs ?: nowMs(),
                    )
                    entries = entries + ChatTimelineItem.Message(note)
                    if (eventSeq != null) messageSeqById[id] = eventSeq
                }
                else -> {
                    // Unknown/future durable kind: no timeline entry. NOTE:
                    // maxSeq above already advanced for this event, so it
                    // counts as seen - a new durable kind must add branches
                    // here, in live applyEvent, and in isDurableEventType,
                    // or it will be silently lost after replay.
                    Log.w(TAG, "replayTimeline: unknown event type=$type seq=${eventSeq ?: seq} (maxSeq advanced)")
                }
            }
        }
        interruptedCalls.forEach { callId ->
            if (callId.isNotBlank() && seenToolResults.add(callId)) {
                val name = toolNames[callId]?.takeIf { it.isNotBlank() } ?: "tool"
                val args = toolArgs[callId].orEmpty()
                // Same shape as the snapshot unfinished row: no
                // invented "interrupted: <callId>" output text.
                val createdAt = lastEventTs ?: nowMs()
                val startedAt = toolCallTs[callId] ?: createdAt
                entries = upsertTool(
                    entries,
                    ToolRun(
                        id = callId,
                        name = name,
                        args = args,
                        argsSummary = toolArgsSummary(args, name),
                        output = "",
                        running = false,
                        isError = true,
                        truncated = false,
                        createdAt = createdAt,
                        startedAt = startedAt,
                        finishedAt = startedAt,
                        errorCode = "Cancelled",
                    ),
                )
            }
        }
        interruptedTurns.forEach { turnId ->
            if (turnId.isNotBlank()) {
                entries = entries + ChatTimelineItem.Message(
                    ChatMessage(
                        id = "interrupted-$turnId",
                        role = "cancel",
                        text = "interrupted turn $turnId (no turn.finished)",
                        createdAt = lastEventTs ?: nowMs(),
                    ),
                )
            }
        }
        return ReplayTimelineResult(entries, maxSeq)
    }

    /**
     * Maps the engine-folded snapshot timeline (`project_timeline`) to chat
     * rows, mirroring replayTimeline semantics: empty assistant bubbles are
     * skipped, plain completed notices disappear via turnNotice, unresolved
     * tool rows become interrupted placeholders, and interrupted turns get
     * the trailing cancel message. The caller falls back to replayTimeline
     * when the snapshot carries no timeline (older engine).
     */
    private fun mapTimelineItems(
        items: List<JsonObject>,
        interruptedTurns: List<String>,
        snapshotLastSeq: Long? = null,
        snapshotLastEventTs: Long? = null,
    ): ReplayTimelineResult {
        // Watermark prefers the engine snapshot scalars (`last_seq` /
        // `last_event_ts`, folded pre-projection over the raw journal
        // events): timeline rows alone undercount — a merged tool row
        // keeps its call-site seq/ts (the result's seq appears in no
        // row) and synthetic assistant rows project nothing, so a
        // timeline-derived cursor would let replay double-apply the
        // tail. The timeline-derived values remain only as the
        // fallback for older engines that send no scalars.
        var maxSeq = -1L
        var lastEventTs: Long? = null
        messageSeqById.clear()
        var entries: List<ChatTimelineItem> = emptyList()
        items.forEachIndexed { index, item ->
            val seqValue = item.longOrNull("seq")
            val seq = seqValue?.toString() ?: index.toString()
            val ts = item.longOrNull("ts")
            if (seqValue != null && seqValue > maxSeq) maxSeq = seqValue
            ts?.let { lastEventTs = it }
            when (item.stringOrNull("kind")) {
                "message" -> {
                    val role = item.stringOrNull("role").orEmpty()
                    val text = item.stringOrNull("text").orEmpty()
                    val thinking = item.stringOrNull("thinking").orEmpty()
                    if (role == "assistant" && text.isEmpty() && thinking.isEmpty()) {
                        return@forEachIndexed
                    }
                    val id = "event-$seq-$index"
                    val usage = parseAssistantUsage(item["usage"])
                    entries = entries + ChatTimelineItem.Message(
                        ChatMessage(
                            id = id,
                            role = role,
                            text = text,
                            thinking = thinking,
                            tokensIn = usage?.inputTokens,
                            tokensOut = usage?.outputTokens,
                            cacheRead = usage?.cacheReadTokens,
                            cacheWrite = usage?.cacheWriteTokens,
                            ttftMs = usage?.ttftMs,
                            durationMs = usage?.durationMs,
                            model = item.stringOrNull("model")?.takeIf { it.isNotBlank() },
                            cost = usage?.cost,
                            premiumRequests = usage?.premiumRequests,
                            createdAt = ts ?: nowMs(),
                            seq = seqValue,
                            turnId = item.stringOrNull("turn_id").orEmpty(),
                            attachments = parseAttachments(item["attachments"])
                                .map { it.toChatAttachment() },
                        ),
                    )
                    if (seqValue != null) messageSeqById[id] = seqValue
                }
                "tool" -> {
                    val tool = snapshotToolRun(item, ts, nowMs()) ?: return@forEachIndexed
                    entries = upsertTool(entries, tool)
                }
                "notice" -> {
                    val id = "event-$seq-$index"
                    val notice = turnNotice(
                        status = item.stringOrNull("status") ?: "completed",
                        error = item.objectOrNull("error"),
                        reason = item.stringOrNull("reason"),
                        id = id,
                        createdAt = ts ?: nowMs(),
                    )
                    if (notice != null) {
                        entries = entries + ChatTimelineItem.Message(notice)
                        if (seqValue != null) messageSeqById[id] = seqValue
                    }
                }
                "compaction" -> {
                    val id = "event-$seq-$index"
                    val note = compactionNote(
                        tokensBefore = item.longOrNull("tokens_before"),
                        tokensAfter = item.longOrNull("tokens_after"),
                        id = id,
                        createdAt = ts ?: nowMs(),
                    )
                    entries = entries + ChatTimelineItem.Message(note)
                    if (seqValue != null) messageSeqById[id] = seqValue
                }
                else -> {
                    Log.w(TAG, "mapTimelineItems: unknown kind=${item.stringOrNull("kind")} seq=$seq")
                }
            }
        }
        interruptedTurns.forEach { turnId ->
            if (turnId.isNotBlank()) {
                entries = entries + ChatTimelineItem.Message(
                    ChatMessage(
                        id = "interrupted-$turnId",
                        role = "cancel",
                        text = "interrupted turn $turnId (no turn.finished)",
                        createdAt = snapshotLastEventTs ?: lastEventTs ?: nowMs(),
                    ),
                )
            }
        }
        return ReplayTimelineResult(entries, snapshotLastSeq ?: maxSeq)
    }

    private fun resetReplayWatermark(sessionId: String? = null, maxSeq: Long = -1L) {
        lastReplayedSessionId = sessionId
        lastReplayedSeq = maxSeq
    }

    /** Subtle timeline note for a durable `session.compacted` event
     *  (engine `TimelineItem::Compaction` rows and live events alike):
     *  counts only — the summary text stays in the journal/snapshot. */
    private fun compactionNote(
        tokensBefore: Long?,
        tokensAfter: Long?,
        id: String,
        createdAt: Long? = null,
    ): ChatMessage {
        val text = if (tokensBefore != null && tokensAfter != null && tokensBefore > 0L) {
            "Context compacted | $tokensBefore → $tokensAfter tokens"
        } else {
            "Context compacted"
        }
        return ChatMessage(
            id = id,
            role = "compaction",
            text = text,
            createdAt = createdAt ?: nowMs(),
        )
    }

    private fun turnNotice(
        status: String,
        error: JsonObject?,
        reason: String?,
        id: String,
        createdAt: Long? = null,
    ): ChatMessage? {
        val message = if (error != null) {
            val code = error.stringOrNull("code")
            val text = error.stringOrNull("message")
            listOfNotNull(code, text).joinToString(": ")
        } else {
            null
        }
        val timestamp = createdAt ?: nowMs()
        // Status outranks the error object: a cancelled turn carrying
        // an error payload must classify as cancel (role "cancel"),
        // not as a failure (role "status") — otherwise the digest
        // outcome never shows the cancelled indicator.
        val cancelText = listOfNotNull(
            reason?.takeIf { it.isNotBlank() },
            message?.takeIf { it.isNotBlank() },
        ).firstOrNull()
        return when {
            status == "cancelled" || status == "canceled" -> ChatMessage(
                id = id,
                role = "cancel",
                text = cancelText ?: "cancelled",
                createdAt = timestamp,
            )
            status == "interrupted" -> ChatMessage(
                id = id,
                role = "cancel",
                // summarizeTurn derives Interrupted from the notice
                // text containing "interrupt" — guarantee the marker
                // regardless of reason wording.
                text = cancelText?.let {
                    if (it.startsWith("interrupted", ignoreCase = true)) it else "interrupted: $it"
                } ?: "interrupted",
                createdAt = timestamp,
            )
            !message.isNullOrBlank() -> ChatMessage(
                id = id,
                role = "status",
                text = message,
                createdAt = timestamp,
            )
            status == "failed" -> ChatMessage(
                id = id,
                role = "status",
                text = reason?.takeIf { it.isNotBlank() } ?: "failed",
                createdAt = timestamp,
            )
            else -> null
        }
    }


    fun quoteMessage(message: ChatMessage) {
        val text = message.text.trim()
        if (text.isEmpty()) return
        val capped = if (text.length <= MAX_QUOTE_CHARS) {
            text
        } else {
            text.take(MAX_QUOTE_CHARS - 1).trimEnd() + "…"
        }
        val quoted = capped.lineSequence().joinToString("\n") { line ->
            if (line.isEmpty()) ">" else "> $line"
        }
        _state.update { state ->
            val current = state.input
            val next = if (current.isBlank()) {
                "$quoted\n\n"
            } else {
                "$quoted\n\n$current"
            }
            state.copy(input = next)
        }
    }

    fun sendMessage() {
        val snapshot = _state.value
        if (snapshot.sessionInfo.corrupt) return
        if (!snapshot.connected) return
        // No sends during session ops (rewind/open): live events are
        // suppressed or the snapshot is mid-reload in those windows.
        if (snapshot.sessionBusy) return
        val sessionId = snapshot.sessionId
        if (sessionId == null) {
            _state.update { it.copy(error = "no active session") }
            return
        }
        val text = snapshot.input.trim()
        val attachments = snapshot.pendingAttachments
        if (text.isEmpty() && attachments.isEmpty()) return
        if (snapshot.model.isBlank()) {
            _state.update { it.copy(error = "select a model first") }
            return
        }
        val promptId = UUID.randomUUID().toString()
        val model = snapshot.model.trim()
        val queuedWhileRunning = snapshot.running
        if (snapshot.running) {
            // Steer queued in the engine while a turn runs: no optimistic
            // bubble yet — the journaled UserMessage arrives live when
            // the steer is absorbed into the running turn (or when it
            // drains as a follow-up after a cancel/failure).
            // Stats increment on that live event, not here: abort-dropped steers
            // are never journaled and must not inflate the counter.
            _state.update { state ->
                state.copy(
                    input = "",
                    error = null,
                    rateLimitRetryAfterMs = null,
                    rateLimitDeadlineMs = null,
                    pendingAttachments = emptyList(),
                )
            }
        } else {
            activeTurnStarted = false
            askCoordinator.invalidateAsk()
            _state.update { state ->
                state.copy(
                    input = "",
                    running = true,
                    cancelling = false,
                    approval = null,
                    pendingApprovals = emptyList(),
                    approvalReceipt = null,
                    ask = null,
                    askSubmitting = false,
                    error = null,
                    rateLimitRetryAfterMs = null,
                    rateLimitDeadlineMs = null,
                    pendingAttachments = emptyList(),
                    phase = UiPhase.Thinking,
                    sessionStats = state.sessionStats?.copy(
                        userMessages = state.sessionStats.userMessages + 1,
                    ),
                    timeline = state.timeline + ChatTimelineItem.Message(
                        ChatMessage(
                            id = "user-$promptId",
                            role = "user",
                            text = text,
                            createdAt = nowMs(),
                            attachments = attachments.map { it.toChatAttachment() },
                        ),
                    ),
                )
            }
        }
        // Fence the poll-loop stale-running probe against this RPC:
        // incremented synchronously before launch, decremented in the
        // finally below when the response lands (post-response handling
        // is synchronous on the main dispatcher, so nothing can
        // interleave between decrement and completion).
        inFlightTurnRpcs++
        viewModelScope.launch {
            val response = try {
                sendRequest(
                    "turn.prompt",
                    Json.encodeToJsonElement(
                        TurnPromptParams(
                            sessionId = sessionId,
                            promptId = promptId,
                            text = text,
                            model = model,
                            attachments = attachments.map { attachment ->
                                Attachment(
                                    kind = attachment.kind,
                                    mime = attachment.mime,
                                    name = attachment.name.takeIf { it.isNotBlank() },
                                    dataBase64 = attachment.dataBase64,
                                )
                            },
                        ),
                    ).jsonObject,
                )
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                // Transport failure: same restore path as a rejected send
                // (the seq guard below keeps a landed-but-unacknowledged
                // prompt from being restored as a duplicate draft).
                buildJsonObject {
                    put("ok", false)
                    putJsonObject("error") {
                        put("code", "Internal")
                        put("message", failure.message ?: "send failed")
                    }
                }
            } finally {
                inFlightTurnRpcs--
            }
            if (response.boolOrNull("ok") == true) {
                // Fork-from-message needs this message's journal seq; the
                // engine returns it on turn.prompt (additive `seq` field).
                response.objectOrNull("result")?.longOrNull("seq")?.let { seq ->
                    messageSeqById["user-$promptId"] = seq
                }
                // Send-while-running ack without a seq: the engine queued
                // the steer (seq=None reply) instead of journaling it.
                // Show a removable chip keyed by prompt_id until the live
                // user.message journals it (or queue.list reconciliation
                // after a cancelled finish drops it). A seq-bearing ack
                // means the prompt already journaled — no chip.
                if (queuedWhileRunning &&
                    response.objectOrNull("result")?.longOrNull("seq") == null
                ) {
                    val queuedTurnId = response.objectOrNull("result")
                        ?.stringOrNull("turn_id").orEmpty()
                    _state.update { state ->
                        if (state.sessionId != sessionId ||
                            state.queuedPrompts.any { it.promptId == promptId } ||
                            messageSeqById.containsKey("user-$promptId")
                        ) {
                            state
                        } else {
                            state.copy(
                                queuedPrompts = state.queuedPrompts + UiQueuedPrompt(
                                    promptId = promptId,
                                    text = text,
                                    turnId = queuedTurnId,
                                    attachments = attachments,
                                ),
                            )
                        }
                    }
                }
            }
            if (response.boolOrNull("ok") != true &&
                !messageSeqById.containsKey("user-$promptId")
            ) {
                // Rejected/failed send, and no live user.message journaled
                // this prompt_id (a known seq means the send landed despite
                // the failed response — keep the bubble, draft, and stats;
                // turn.finished settles `running`). Restore the draft —
                // prepended to any text typed since, mirroring the OMP
                // Alt+Up dequeue (input-controller.ts restoreQueuedMessagesToEditor)
                // — undo the stat increment, and drop the optimistic
                // bubble so no phantom message survives the failure.
                // A queued steer leaves the running turn untouched.
                val optimisticId = "user-$promptId"
                _state.update { state ->
                    val restoredInput = when {
                        state.input.isBlank() -> text
                        state.input.trim() == text -> state.input
                        else -> "$text\n\n${state.input}"
                    }
                    val restoredStats = if (queuedWhileRunning) {
                        state.sessionStats
                    } else {
                        state.sessionStats?.copy(
                            userMessages = (state.sessionStats.userMessages - 1).coerceAtLeast(0),
                        )
                    }
                    val restoredAttachments = (attachments + state.pendingAttachments)
                        .take(MAX_PENDING_ATTACHMENTS)
                    val restoreError = if (attachments.size + state.pendingAttachments.size > MAX_PENDING_ATTACHMENTS) {
                        "${responseError(response)} (some attachments could not be restored: limit $MAX_PENDING_ATTACHMENTS)"
                    } else {
                        responseError(response)
                    }
                    if (queuedWhileRunning) {
                        state.copy(
                            input = restoredInput,
                            error = restoreError,
                            pendingAttachments = restoredAttachments,
                            sessionStats = restoredStats,
                        )
                    } else {
                        state.copy(
                            input = restoredInput,
                            running = false,
                            cancelling = false,
                            phase = UiPhase.Ready,
                            error = restoreError,
                            pendingAttachments = restoredAttachments,
                            sessionStats = restoredStats,
                            timeline = state.timeline.filterNot {
                                it is ChatTimelineItem.Message && it.message.id == optimisticId
                            },
                        )
                    }
                }
            }
        }
    }

    fun cancelTurn() {
        val snapshot = _state.value
        if (!snapshot.running || snapshot.cancelling) return
        if (snapshot.sessionBusy) return
        val sessionId = snapshot.sessionId ?: return
        _state.update { it.copy(cancelling = true) }
        inFlightTurnRpcs++
        viewModelScope.launch {
            val response =
                try {
                    sendRequest(
                        "turn.cancel",
                        Json.encodeToJsonElement(TurnCancelParams(sessionId = sessionId)).jsonObject,
                    )
                } finally {
                    inFlightTurnRpcs--
                }
            if (response.boolOrNull("ok") != true) {
                _state.update {
                    it.copy(cancelling = false, error = responseError(response))
                }
            }
        }
    }

    /** Rebuilds the draft with restored queued texts prepended (mirrors
     * the failed-send restore in [sendMessage]): blank draft takes the
     * texts as-is, an already-identical draft is kept, otherwise the
     * restored block (FIFO order) goes on top. */
    private fun restoredDraft(current: String, restoredTexts: List<String>): String {
        // Blank texts (attachments-only queued prompts) contribute no
        // block, so they never prepend a leading "\n\n" to the draft.
        val texts = restoredTexts.filter { it.isNotBlank() }
        if (texts.isEmpty()) return current
        val block = texts.joinToString("\n\n")
        return when {
            current.isBlank() -> block
            current.trim() == block -> current
            else -> "$block\n\n$current"
        }
    }

    /** Attachments from a timeline item, journal event, live
     *  `user.message`, or `queue.list` entry (`attachments` additive
     *  engine field; absent decodes to empty). Entries without a
     *  usable kind/mime/data are skipped rather than rendered blank. */
    private fun parseAttachments(element: JsonElement?): List<UiAttachment> {
        val array = element as? JsonArray ?: return emptyList()
        return array.mapNotNull { entry ->
            (entry as? JsonObject)?.let { parseAttachmentEntry(it) }
        }.take(MAX_PENDING_ATTACHMENTS)
    }


    /** Remove one queued prompt (chip X): asks the engine to drop it via
     * `queue.drop`. Only a `dropped: true` ack removes the chip and
     * restores its text to the draft — `dropped: false` means the prompt
     * already journaled (its live `user.message` removes the chip) or was
     * abort-dropped (the cancelled-finish reconciliation settles it), so
     * restoring here would duplicate a journaled message. */
    fun dropQueuedPrompt(promptId: String) {
        val snapshot = _state.value
        val chip = snapshot.queuedPrompts.firstOrNull { it.promptId == promptId } ?: return
        val sessionId = snapshot.sessionId ?: return
        viewModelScope.launch {
            val response = try {
                sendRequest(
                    "queue.drop",
                    Json.encodeToJsonElement(QueueDropParams(sessionId = sessionId, promptId = promptId)).jsonObject,
                )
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                buildJsonObject {
                    put("ok", false)
                    putJsonObject("error") {
                        put("code", "Internal")
                        put("message", failure.message ?: "drop failed")
                    }
                }
            }
            val result = response.objectOrNull("result")
            if (response.boolOrNull("ok") == true) {
                if (result?.boolOrNull("dropped") == true) {
                    _state.update { state ->
                        if (state.sessionId != sessionId ||
                            state.queuedPrompts.none { it.promptId == promptId }
                        ) {
                            state
                        } else {
                            state.copy(
                                queuedPrompts = state.queuedPrompts.filterNot {
                                    it.promptId == promptId
                                },
                                input = restoredDraft(state.input, listOf(chip.text)),
                                pendingAttachments = (chip.attachments + state.pendingAttachments)
                                    .take(MAX_PENDING_ATTACHMENTS),
                                error = if (chip.attachments.size + state.pendingAttachments.size > MAX_PENDING_ATTACHMENTS) {
                                    "some attachments could not be restored: limit $MAX_PENDING_ATTACHMENTS"
                                } else {
                                    state.error
                                },
                            )
                        }
                    }
                } else if (messageSeqById.containsKey("user-$promptId")) {
                    // Already journaled: the live user.message raced ahead of
                    // the ack, so dropped=false and the chip is stale. Remove
                    // it without draft restore (the message is in history).
                    _state.update { state ->
                        if (state.sessionId == sessionId) {
                            state.copy(
                                queuedPrompts = state.queuedPrompts.filterNot {
                                    it.promptId == promptId
                                },
                            )
                        } else {
                            state
                        }
                    }
                }
            } else {
                _state.update { state ->
                    if (state.sessionId == sessionId &&
                        state.queuedPrompts.any { it.promptId == promptId }
                    ) {
                        state.copy(error = responseError(response))
                    } else {
                        state
                    }
                }
            }
        }
    }

    /** Abort-drop reconciliation (OMP `clearQueue({forInterrupt})`
     * restores the dropped user messages to the editor, agent-session.ts:
     * 6834-6848): the cancel path drops the engine queue server-side, so
     * after a cancelled `turn.finished` the `queue.list` snapshot is the
     * source of truth — chips it no longer lists were dropped and their
     * texts return to the draft. Two passes: `turn.finished` is journaled
     * just before the actor drops the queue, so an immediate list can
     * race the drop; the second pass after a beat settles it. */
    private fun reconcileQueuedPromptsAfterCancel() {
        if (_state.value.queuedPrompts.isEmpty()) return
        val sessionId = _state.value.sessionId ?: return
        viewModelScope.launch {
            repeat(2) { pass ->
                if (pass > 0) delay(500)
                if (_state.value.sessionId != sessionId) return@launch
                if (_state.value.queuedPrompts.isEmpty()) return@launch
                val response = try {
                    sendRequest(
                        "queue.list",
                        Json.encodeToJsonElement(QueueListParams(sessionId = sessionId)).jsonObject,
                    )
                } catch (cancelled: kotlinx.coroutines.CancellationException) {
                    throw cancelled
                } catch (failure: Exception) {
                    Log.w(TAG, "queue.list reconciliation failed: ${failure.message}")
                    null
                }
                if (response?.boolOrNull("ok") != true) return@repeat
                val serverQueue = (response.objectOrNull("result")?.get("queue") as? JsonArray)
                    ?.mapNotNull { it as? JsonObject }
                    ?.mapNotNull { entry ->
                        val pid = entry.stringOrNull("prompt_id")?.takeIf { it.isNotBlank() }
                            ?: return@mapNotNull null
                        UiQueuedPrompt(
                            promptId = pid,
                            text = entry.stringOrNull("text").orEmpty(),
                            turnId = entry.stringOrNull("turn_id").orEmpty(),
                            attachments = parseAttachments(entry["attachments"]),
                        )
                    }
                    .orEmpty()
                _state.update { state ->
                    if (state.sessionId != sessionId) {
                        state
                    } else {
                        val vanished = state.queuedPrompts.filter { chip ->
                            serverQueue.none { it.promptId == chip.promptId }
                        }
                        state.copy(
                            queuedPrompts = serverQueue,
                            input = restoredDraft(
                                state.input,
                                vanished.map { it.text },
                            ),
                            pendingAttachments = (vanished.flatMap { it.attachments } +
                                state.pendingAttachments).take(MAX_PENDING_ATTACHMENTS),
                            error = if (vanished.flatMap { it.attachments }.size + state.pendingAttachments.size > MAX_PENDING_ATTACHMENTS) {
                                "some attachments could not be restored: limit $MAX_PENDING_ATTACHMENTS"
                            } else {
                                state.error
                            },
                        )
                    }
                }
            }
        }
    }

    fun respondApproval(allow: Boolean) = askCoordinator.respondApproval(allow)

    /** Show [approval] as the sent receipt for ~1.2s; the queue head
     *  has already advanced underneath. A newer receipt replaces this
     *  one, and a stale timer never clears a different requestId. */
    private fun showApprovalReceipt(approval: UiApproval) {
        _state.update { it.copy(approvalReceipt = approval) }
        viewModelScope.launch {
            delay(1_200)
            _state.update { state ->
                if (state.approvalReceipt?.requestId == approval.requestId) {
                    state.copy(approvalReceipt = null)
                } else {
                    state
                }
            }
        }
    }

    /** Answer the pending `ask` prompt (mirrors respondApproval). */
    fun respondAsk(answers: List<UiAskAnswer>, cancelled: Boolean) =
        askCoordinator.respondAsk(answers, cancelled)

    private suspend fun start() {
        saveCurrentDraft()
        pendingPartialArgs.clear()
        activeTurnStarted = false
        currentAssistantMessageId = null
        knownToolCalls.clear()
        messageSeqById.clear()
        resetReplayWatermark()
        askCoordinator.invalidateAsk()
        _state.update {
            it.copy(
                connecting = true,
                connected = false,
                sessionId = null,
                timeline = emptyList(),
                queuedPrompts = emptyList(),
                sessions = emptyList(),
                sessionsOpen = false,
                sessionsLoading = false,
                sessionBusy = false,
                running = false,
                cancelling = false,
                approval = null,
                pendingApprovals = emptyList(),
                approvalSubmitting = false,
                approvalReceipt = null,
                ask = null,
                askSubmitting = false,
                sessionInfo = UiSessionInfo(),
                phase = UiPhase.Connecting,
                error = null,
                contextPercent = null,
                sessionStats = null,
                turnSummaries = emptyList(),
            )
        }
        val connected = runtime.connect()
        if (connected.isFailure) {
            _state.update {
                it.copy(
                    connected = false,
                    connecting = false,
                    phase = UiPhase.Error,
                    error = connected.exceptionOrNull()?.message ?: "connection failed",
                )
            }
            return
        }
        withContext(Dispatchers.IO) {
            cachedManagementSecret = runCatching { runtime.managementSecret() }.getOrNull()
        }
        fetchModelOptions().fold(
            onSuccess = { options -> applyModelOptions(options) },
            onFailure = { failure ->
                _state.update {
                    it.copy(
                        models = emptyList(),
                        modelOptions = emptyList(),
                        model = "",
                        modelsLoading = false,
                        error = failure.message ?: "failed to load models",
                    )
                }
            },
        )
        _state.update { it.copy(connected = true, userStopped = false) }
        val lastOpenedId = runtime.lastOpenedSessionId()?.takeIf { it.isNotBlank() }
        if (lastOpenedId != null) {
            openSessionInternal(lastOpenedId)
        }
        if (_state.value.sessionId == null) {
            createSession()
        }
        if (_state.value.sessionId == null) {
            _state.update {
                it.copy(
                    connected = false,
                    connecting = false,
                    phase = UiPhase.Error,
                    error = it.error ?: "session creation failed",
                )
            }
            return
        }
        _state.update { it.copy(connecting = false, phase = UiPhase.Ready) }
        startPolling()
    }

    /**
     * Legacy ids-only path kept while callers migrate gradually to
     * [fetchModelOptions]; prefer the metadata-carrying variant.
     */
    private suspend fun fetchModels(): Result<List<String>> =
        fetchModelOptions().map { options -> options.map { it.modelId } }

    private suspend fun fetchModelOptions(): Result<List<ChatModelOption>> {
        val response = sendRequest("models.list", buildJsonObject {})
        if (response.boolOrNull("ok") != true) {
            return Result.failure(IllegalStateException(responseError(response)))
        }
        val array = response.objectOrNull("result")?.get("models") as? JsonArray
            ?: return Result.success(emptyList())
        val providers = mutableMapOf<String, String>()
        val displayNames = mutableMapOf<String, String>()
        val options = array.mapNotNull { element ->
            val obj = element as? JsonObject ?: return@mapNotNull null
            val id = obj.stringOrNull("id")?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            val provider = obj.stringOrNull("owned_by")?.takeIf { it.isNotBlank() }.orEmpty()
            val displayName = obj.stringOrNull("display_name")?.takeIf { it.isNotBlank() }.orEmpty()
            if (provider.isNotEmpty()) providers[id] = provider
            if (displayName.isNotEmpty()) displayNames[id] = displayName
            ChatModelOption(
                provider = provider,
                modelId = id,
                displayName = displayName,
                reasoning = obj.boolOrNull("reasoning")
                    ?: obj.objectOrNull("capabilities")?.boolOrNull("reasoning"),
                inputModalities = parseModelModalities(obj),
                contextWindow = firstLongOrNull(
                    obj,
                    "context_window",
                    "context_length",
                    "contextWindow",
                    "max_context_length",
                ),
                maxOutputTokens = firstLongOrNull(
                    obj,
                    "max_output_tokens",
                    "max_tokens",
                    "max_completion_tokens",
                ),
                cost = parseModelCost(obj),
            )
        }
        _state.update {
            it.copy(
                modelProviders = providers,
                modelDisplayNames = displayNames,
            )
        }
        return Result.success(options)
    }

    private fun parseModelModalities(obj: JsonObject): List<String> {
        val element = obj["input"] ?: obj["input_modalities"] ?: obj["modalities"]
            ?: obj.objectOrNull("capabilities")?.get("input")
        val items = when (element) {
            is JsonArray -> element.mapNotNull { (it as? JsonPrimitive)?.contentOrNull }
            is JsonPrimitive -> element.contentOrNull?.split(',').orEmpty()
            else -> emptyList()
        }
        val modalities = items.map { it.trim() }.filter { it.isNotEmpty() }
        if (modalities.isNotEmpty()) return modalities
        return if (obj.objectOrNull("capabilities")?.boolOrNull("vision") == true) {
            listOf("image")
        } else {
            emptyList()
        }
    }

    private fun parseModelCost(obj: JsonObject): ChatModelCost? {
        val block = obj.objectOrNull("cost") ?: obj.objectOrNull("pricing") ?: return null
        fun rate(vararg keys: String): Double? = keys.firstNotNullOfOrNull { key ->
            val primitive = block[key] as? JsonPrimitive
                ?: return@firstNotNullOfOrNull null
            val value = primitive.doubleOrNull
                ?: primitive.contentOrNull?.trim()?.toDoubleOrNull()
            value?.takeIf { it.isFinite() && it >= 0.0 }
        }
        val cost = ChatModelCost(
            input = rate("input", "prompt"),
            output = rate("output", "completion"),
            cacheRead = rate("cache_read", "cacheRead", "cache_read_tokens"),
            cacheWrite = rate("cache_write", "cacheWrite", "cache_write_tokens"),
        )
        return if (cost.input == null && cost.output == null &&
            cost.cacheRead == null && cost.cacheWrite == null
        ) {
            null
        } else {
            cost
        }
    }

    private fun firstLongOrNull(obj: JsonObject, vararg keys: String): Long? =
        keys.firstNotNullOfOrNull { obj.longOrNull(it) }

    private suspend fun createSession() {
        val response = sendRequest("session.create", Json.encodeToJsonElement(SessionCreateParams()).jsonObject)
        if (response.boolOrNull("ok") != true) {
            _state.update { it.copy(error = responseError(response)) }
            return
        }
        val header = parseSessionHeader(response.objectOrNull("result")?.objectOrNull("session"))
        if (header == null) {
            _state.update { it.copy(error = "session.create returned no session id") }
            return
        }
        val sessionId = header.id
        saveCurrentDraft()
        pendingPartialArgs.clear()
        pendingOverflowResyncSessionId = null
        runtime.setLastOpenedSessionId(sessionId)
        activeTurnStarted = false
        currentAssistantMessageId = null
        messageSeqById.clear()
        knownToolCalls.clear()
        resetReplayWatermark(sessionId)
        askCoordinator.invalidateAsk()
        _state.update {
            it.copy(
                sessionId = sessionId,
                timeline = emptyList(),
                queuedPrompts = emptyList(),
                approval = null,
                pendingApprovals = emptyList(),
                approvalReceipt = null,
                approvalSubmitting = false,
                ask = null,
                askSubmitting = false,
                running = false,
                cancelling = false,
                sessionsOpen = false,
                sessionInfo = UiSessionInfo(
                    workspace = header.workspace,
                    createdAt = header.createdAt,
                    lastSeq = -1L,
                    interruptedCalls = 0,
                    interruptedTurns = 0,
                ),
                error = if (it.models.isEmpty()) it.error else null,
                phase = UiPhase.Ready,
                sessionStats = null,
                turnSummaries = emptyList(),
                contextPercent = null,
                input = "",
                pendingAttachments = emptyList(),
            )
        }
        fetchSessions()
    }

    /**
     * Poll-loop resync serialized against user RPCs: sessionBusy fences
     * the sendMessage/openSession/newSession/deleteSession guards for
     * the whole suspending reopen, so a user action cannot race it and
     * clobber state. Callers must already hold the idle fence
     * (!sessionBusy). Returns true when openSessionInternal returned
     * normally (including its ok:false backend-error path, surfaced via
     * state), false when it threw — callers retain any pending mark on
     * false so a later poll retries.
     */
    private suspend fun resyncSessionFromPoll(
        sessionId: String,
        source: String,
    ): Boolean {
        _state.update { it.copy(sessionBusy = true) }
        return try {
            openSessionInternal(sessionId)
            true
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            Log.w(TAG, "poll: resync after $source failed: ${failure.message}")
            false
        } finally {
            _state.update { it.copy(sessionBusy = false) }
        }
    }

    /** Non-destructive authoritative check via session.status: true
     *  only when the backend explicitly reports an *active, matched*
     *  actor with no running turn for the session (stale-running
     *  confirmed). Running, a mismatched/no-active report, a missing
     *  result, a timeout, or an RPC error all return false — callers
     * must leave a live/inconclusive turn untouched. The engine
     * bounds its own probe (`SESSION_STATUS_TIMEOUT` in engine.rs),
     * so the RPC always returns and the Binder call completes;
     * [SESSION_STATUS_PROBE_TIMEOUT_MS] here is only an outer
     * cooperative guard — it cannot interrupt a blocking Binder/JNI
     * call mid-flight. On timeout this returns false, the fence
     * releases, and the pending-overflow resync mark stays set for
     * a later retry. */
    private suspend fun sessionStatusConfirmsStaleRunning(sessionId: String): Boolean {
        val response =
            withTimeoutOrNull(SESSION_STATUS_PROBE_TIMEOUT_MS) {
                sendRequest(
                    "session.status",
                    buildJsonObject { put("session_id", sessionId) },
                )
            } ?: return false
        if (response.boolOrNull("ok") != true) return false
        return sessionStatusConfirmsStale(response.objectOrNull("result"))
    }

    private fun startPolling() {
        pollJob?.cancel()
        pollJob = viewModelScope.launch {
            while (isActive) {
                if (runtime.disconnected.value) {
                    handleDisconnected()
                    break
                }
                val batchEpoch = rewindController.epoch
                val batchSessionId = _state.value.sessionId
                val drained = runtime.drainEvents()
                val rawEvents = drained.events
                var malformedDurable = false
                val events = if (rawEvents.isEmpty()) {
                    emptyList()
                } else {
                    withContext(Dispatchers.IO) {
                        rawEvents.mapNotNull { raw ->
                            runCatching { Json.parseToJsonElement(raw).jsonObject }.getOrNull()
                                ?: run {
                                    Log.w(TAG, "poll: dropped malformed event payload (${raw.take(120)})")
                                    if (looksDurablePayload(raw)) malformedDurable = true
                                    null
                                }
                        }
                    }
                }
                val (liveEvents, bridgeOverflow) = stripBridgeOverflowMarkers(events)
                // Attribute the marker to the session active now that it
                // is observed, not batchSessionId captured before the
                // suspending drain: a switch during drain must not
                // re-fence this session's drops onto the old session.
                val overflowSessionId = if (bridgeOverflow) _state.value.sessionId else null
                if (bridgeOverflow) {
                    Log.w(
                        TAG,
                        "poll: dropped ${events.size - liveEvents.size} bridge.overflow marker(s)",
                    )
                }
                // Liveness for the stale-running quiet window counts
                // only events applyEvents actually accepted for the
                // active session (post-apply, below) — events merely
                // observed in the batch but rejected (stale epoch,
                // suppressed, duplicate durable seq, other session,
                // unfenced delta) must not defer the probe.
                val acceptedLiveEvent = applyEvents(liveEvents, batchEpoch)
                if (acceptedLiveEvent) {
                    lastLivePollEventMs = nowMs()
                }
                if (_state.value.running && foreground) {
                    tickerMs.value = System.currentTimeMillis()
                }
                if (overflowSessionId != null) {
                    // Every marker (also for the already-pending
                    // session) restarts the probe window at receipt
                    // time: drops are still occurring, so the turn is
                    // not yet provably silent-stale, and repeated
                    // markers keep pushing the first probe out by a
                    // full quiet window instead of probing every
                    // poll. The marker itself is not an accepted
                    // event, so it does not bump liveness — the
                    // probe timestamp alone enforces the quiet
                    // window after the last marker.
                    if (pendingOverflowResyncSessionId != overflowSessionId) {
                        pendingOverflowResyncSessionId = overflowSessionId
                    }
                    lastOverflowProbeMs = nowMs()
                }
                if (
                    malformedDurable &&
                    batchSessionId != null &&
                    _state.value.sessionId == batchSessionId &&
                    !_state.value.sessionBusy &&
                    !_state.value.running &&
                    _state.value.approval == null &&
                    _state.value.ask == null &&
                    _state.value.connected
                ) {
                    val malformedResynced = resyncSessionFromPoll(batchSessionId, "malformed durable payload")
                    if (malformedResynced && pendingOverflowResyncSessionId == batchSessionId) {
                        pendingOverflowResyncSessionId = null
                    }
                }

                val pendingOverflowSessionId = pendingOverflowResyncSessionId
                if (pendingOverflowSessionId != null && pendingOverflowSessionId != _state.value.sessionId) {
                    // Session changed since the marker arrived: never
                    // resync against the wrong session.
                    pendingOverflowResyncSessionId = null
                } else if (
                    pendingOverflowSessionId != null &&
                    !(malformedDurable && pendingOverflowSessionId == batchSessionId) &&
                    !_state.value.sessionBusy &&
                    !_state.value.running &&
                    _state.value.approval == null &&
                    _state.value.ask == null &&
                    _state.value.connected
                ) {
                    // openSessionInternal surfaces backend failures via
                    // ok:false in state (authoritative corrupt/not-found,
                    // already shown to the user) instead of throwing.
                    // Clearing on a non-throwing return therefore loses
                    // no transient failure — those throw, retain the
                    // mark, and retry on a later poll. Retaining on
                    // !ok would re-open the session every poll.
                    if (resyncSessionFromPoll(pendingOverflowSessionId, "bridge overflow")) {
                        pendingOverflowResyncSessionId = null
                    }
                } else if (
                    pendingOverflowSessionId != null &&
                    _state.value.running &&
                    !_state.value.sessionBusy &&
                    _state.value.approval == null &&
                    _state.value.ask == null &&
                    _state.value.connected &&
                    inFlightTurnRpcs == 0 &&
                    overflowProbeEligible(
                        nowMs(),
                        lastLivePollEventMs,
                        lastOverflowProbeMs,
                        OVERFLOW_STALE_RUNNING_QUIET_MS,
                    )
                ) {
                    // Stale-running recovery: the dropped batch may have
                    // carried turn.finished, leaving `running` stuck true
                    // and every resync/open path guarded off forever.
                    // After a bounded quiet window with no turn RPC in
                    // flight, probe the read-only session.status: only
                    // an explicit active+matched running=false confirms
                    // staleness and reconciles via the normal resync
                    // (which clears running); running, mismatch/no
                    // active, missing, timeout, or error leaves the turn
                    // untouched and re-probes after another window.
                    // sessionBusy is held across probe + decision +
                    // resync (the re-set inside resyncSessionFromPoll
                    // is synchronous, so no new send can interleave),
                    // bounded by the engine-side probe timeout (the
                    // withTimeoutOrNull here is an outer guard), and
                    // pending/session/connected/RPC state is
                    // rechecked after the probe suspends.
                    lastOverflowProbeMs = nowMs()
                    _state.update { it.copy(sessionBusy = true) }
                    try {
                        val staleConfirmed =
                            try {
                                sessionStatusConfirmsStaleRunning(pendingOverflowSessionId)
                            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                                throw cancelled
                            } catch (failure: Exception) {
                                Log.w(TAG, "poll: bridge overflow status probe failed: ${failure.message}")
                                false
                            }
                        if (staleConfirmed &&
                            pendingOverflowResyncSessionId == pendingOverflowSessionId &&
                            _state.value.sessionId == pendingOverflowSessionId &&
                            _state.value.connected &&
                            inFlightTurnRpcs == 0
                        ) {
                            Log.w(TAG, "poll: bridge overflow left stale running; session.status confirms no running turn")
                            if (resyncSessionFromPoll(pendingOverflowSessionId, "bridge overflow (stale running)")) {
                                pendingOverflowResyncSessionId = null
                            }
                        }
                    } finally {
                        _state.update { it.copy(sessionBusy = false) }
                    }
                }
                if (runtime.disconnected.value) {
                    handleDisconnected()
                    break
                }
                // A capped batch with hasMore still queued drains again
                // immediately; only an exhausted batch sleeps. An empty
                // batch never spins even if hasMore is (incorrectly) set.
                if (!drained.hasMore || rawEvents.isEmpty()) {
                    awaitPollDelay()
                }
            }
        }
    }

    private suspend fun awaitPollDelay() {
        withTimeoutOrNull(pollDelayMs()) {
            pollWake.receive()
        }
    }

    private fun pollDelayMs(): Long {
        if (!foreground) return POLL_INTERVAL_BACKGROUND_MS
        val state = _state.value
        val active = state.running ||
            state.approval != null ||
            state.ask != null ||
            state.providerOpen ||
            state.sessionBusy
        return if (active) POLL_INTERVAL_MS else POLL_INTERVAL_IDLE_MS
    }

    private fun handleDisconnected() {
        pendingPartialArgs.clear()
        pendingOverflowResyncSessionId = null
        activeTurnStarted = false
        currentAssistantMessageId = null
        resetReplayWatermark()
        askCoordinator.invalidateAsk()
        _state.update {
            it.copy(
                connected = false,
                connecting = false,
                running = false,
                cancelling = false,
                approval = null,
                pendingApprovals = emptyList(),
                approvalReceipt = null,
                approvalSubmitting = false,
                ask = null,
                askSubmitting = false,
                sessionsLoading = false,
                sessionsOpen = false,
                sessionInfo = it.sessionInfo.copy(
                    lastSeq = -1L,
                    interruptedCalls = 0,
                    interruptedTurns = 0,
                ),
                phase = UiPhase.Disconnected,
                error = "server connection lost",
                timeline = finishStreaming(it.timeline),
            )
        }
    }

    /** Applies [events] in order; returns true when at least one event
     *  was accepted for the active session (fence-passing delta, or an
     *  [applyEvent] that was not ignored). The poll loop uses this —
     *  never raw batch observation — as liveness for the
     *  stale-running quiet window. */
    private fun applyEvents(events: List<JsonObject>, batchEpoch: Long): Boolean {
        if (events.isEmpty()) return false
        var acceptedAny = false

        val deltaBuffer = StringBuilder()

        fun flushDeltas() {
            if (deltaBuffer.isEmpty()) return
            val text = deltaBuffer.toString()
            deltaBuffer.setLength(0)
            appendAssistantDelta(text)
        }
        for (event in events) {
            val type = event.stringOrNull("type")
            if (type == "assistant.delta") {
                if (!canAcceptAssistantDelta(event)) {
                    flushDeltas()
                    continue
                }
                acceptedAny = true
                val delta = event.stringOrNull("text").orEmpty()
                if (delta.isNotEmpty()) deltaBuffer.append(delta)
                continue
            }
            if (type == "assistant.reasoning_delta") {
                flushDeltas()
                if (canAcceptAssistantDelta(event)) {
                    acceptedAny = true
                    val delta = event.stringOrNull("text").orEmpty()
                    if (delta.isNotEmpty()) appendAssistantReasoning(delta)
                }
                continue
            }
            flushDeltas()
            val eventSession = event.stringOrNull("session_id")
            if (rewindController.isStaleBatch(batchEpoch, eventSession)) {
                // Batch was drained before suppression began (parsed
                // during suspension): its events — durable
                // (assistant.message, tool.result, …) and ephemeral
                // (approval.requested, ask.requested, turn.started, …)
                // alike — predate the rewind reload and must not be
                // applied on top of it. Pre-rewind approval/ask would
                // otherwise surface after unsuppress. Every event
                // reaching this guard from a mismatched-epoch batch is
                // pre-bump for the target session: assistant.delta /
                // reasoning_delta are consumed with `continue` above
                // (fenced by canAcceptAssistantDelta), and the only
                // other delta is tool.arguments_delta, whose handler
                // has no seq fence — exempting it would let a stale
                // pre-rewind fragment create a phantom preview row.
                continue
            }
            if (applyEvent(event)) acceptedAny = true
        }
        flushDeltas()
        return acceptedAny
    }

    private fun canAcceptAssistantDelta(event: JsonObject): Boolean {
        val state = _state.value
        return deltaFenceAccepts(
            eventSessionId = event.stringOrNull("session_id"),
            activeSessionId = state.sessionId,
            running = state.running,
            activeTurnStarted = activeTurnStarted,
        )
    }

    private fun isDurableEventType(type: String): Boolean = when (type) {
        "assistant.message", "tool.result", "turn.finished", "user.message", "session.compacted" -> true
        // Everything else - including future durable kinds - is not
        // watermarked on the live path, so an unhandled durable event is
        // not silently marked seen. Add a new durable kind here together
        // with its replayTimeline and applyEvent branches.
        // session.renamed is deliberately excluded: its title arrives via
        // session.list, not the timeline. session.rewound is excluded too:
        // it is ephemeral and its target_seq is a dropped journal seq,
        // not its own — watermarking it would poison the replay cursor.
        // The session.rewind response path reloads the snapshot instead.
        else -> false
    }

    private fun looksDurablePayload(raw: String): Boolean =
        DURABLE_EVENT_TYPE_MARKERS.any { raw.contains(it) }

    private fun acceptDurableEvent(event: JsonObject): Boolean {
        val state = _state.value
        val sessionId = state.sessionId
        val seq = event.longOrNull("seq")
        if (sessionId != null && state.connected && lastReplayedSessionId == sessionId) {
            if (durableSeqIgnored(seq, lastReplayedSeq)) return false
            if (seq != null) {
                lastReplayedSeq = seq
            }
        }
        if (sessionId != null && seq != null) {
            _state.update { current ->
                if (current.sessionInfo.lastSeq >= seq) {
                    current
                } else {
                    current.copy(sessionInfo = current.sessionInfo.copy(lastSeq = seq))
                }
            }
        }
        return true
    }

    private fun appendAssistantDelta(delta: String) {
        if (delta.isEmpty()) return
        var assignedId = currentAssistantMessageId
        _state.update { state ->
            val result = appendedAssistantDelta(
                timeline = state.timeline,
                existingId = currentAssistantMessageId,
                delta = delta,
                fallbackTs = nowMs(),
            )
            assignedId = result.second
            state.copy(timeline = result.first)
        }
        currentAssistantMessageId = assignedId
    }

    private fun appendAssistantReasoning(delta: String) {
        if (delta.isEmpty()) return
        val existingId = currentAssistantMessageId
        if (existingId == null) {
            val newId = UUID.randomUUID().toString()
            currentAssistantMessageId = newId
            _state.update { state ->
                state.copy(
                    timeline = state.timeline + ChatTimelineItem.Message(
                        ChatMessage(
                            id = newId,
                            role = "assistant",
                            text = "",
                            thinking = delta,
                            streaming = true,
                            createdAt = nowMs(),
                        ),
                    ),
                )
            }
            return
        }
        _state.update { state ->
            val index = state.timeline.indexOfFirst {
                it is ChatTimelineItem.Message && it.message.id == existingId
            }
            if (index < 0) return@update state
            val updated = state.timeline.toMutableList()
            val entry = updated[index] as ChatTimelineItem.Message
            updated[index] = entry.copy(
                message = entry.message.copy(
                    thinking = entry.message.thinking + delta,
                    streaming = true,
                ),
            )
            state.copy(timeline = updated)
        }
    }

    /** Applies one non-delta event; returns false when the event was
     *  ignored (other session, suppressed, duplicate durable seq,
     *  unknown type, or a blank-payload early exit) so the poll loop's
     *  liveness only counts accepted events. */
    private fun applyEvent(event: JsonObject): Boolean {
        val eventSession = event.stringOrNull("session_id")
        if (
            eventSessionIgnored(
                eventSession,
                _state.value.sessionId,
                rewindController.isSuppressed(eventSession),
            )
        ) {
            return false
        }
        val type = event.stringOrNull("type") ?: return false
        if (isDurableEventType(type) && !acceptDurableEvent(event)) return false
        when (type) {
            "turn.started" -> {
                activeTurnStarted = true
                // A cancel can be requested after sendMessage but before this event
                // is polled; keep `cancelling` until turn.finished or cancel failure.
                _state.update {
                    it.copy(
                        running = true,
                        phase = UiPhase.Thinking,
                        error = null,
                        sessionStats = it.sessionStats?.copy(turns = it.sessionStats.turns + 1),
                    )
                }
            }
            "assistant.delta" -> {
                if (canAcceptAssistantDelta(event)) {
                    val delta = event.stringOrNull("text").orEmpty()
                    if (delta.isNotEmpty()) appendAssistantDelta(delta)
                }
            }
            "assistant.reasoning_delta" -> {
                if (canAcceptAssistantDelta(event)) {
                    val delta = event.stringOrNull("text").orEmpty()
                    if (delta.isNotEmpty()) appendAssistantReasoning(delta)
                }
            }
            "user.message" -> {
                val promptId = event.stringOrNull("prompt_id")
                val optimisticId = promptId?.let { "user-$it" }
                val seq = event.longOrNull("seq")
                val turnId = event.stringOrNull("turn_id").orEmpty()
                val liveAttachments = parseAttachments(event["attachments"])
                    .map { it.toChatAttachment() }
                if (seq != null && optimisticId != null) {
                    messageSeqById[optimisticId] = seq
                }
                val fallbackId = "user-seq-$seq"
                if (seq != null && optimisticId == null) {
                    messageSeqById[fallbackId] = seq
                }
                _state.update { state ->
                    val existingIndex = if (optimisticId == null) {
                        -1
                    } else {
                        state.timeline.indexOfFirst {
                            it is ChatTimelineItem.Message && it.message.id == optimisticId
                        }
                    }
                    if (existingIndex >= 0) {
                        val entry = state.timeline[existingIndex] as ChatTimelineItem.Message
                        state.copy(
                            // Journaled now: any queued chip for this
                            // prompt_id is delivered, not pending.
                            queuedPrompts = if (promptId == null) {
                                state.queuedPrompts
                            } else {
                                state.queuedPrompts.filterNot { it.promptId == promptId }
                            },
                            timeline = state.timeline.toMutableList().apply {
                                this[existingIndex] = entry.copy(
                                    message = entry.message.copy(
                                        seq = seq ?: entry.message.seq,
                                        turnId = turnId.ifBlank { entry.message.turnId },
                                        attachments = if (entry.message.attachments.isEmpty()) {
                                            liveAttachments
                                        } else {
                                            entry.message.attachments
                                        },
                                    ),
                                )
                            },
                        )
                    } else {
                        val messageId = optimisticId ?: fallbackId
                        state.copy(
                            queuedPrompts = if (promptId == null) {
                                state.queuedPrompts
                            } else {
                                state.queuedPrompts.filterNot { it.promptId == promptId }
                            },
                            sessionStats = state.sessionStats?.copy(
                                userMessages = state.sessionStats.userMessages + 1,
                            ),
                            timeline = state.timeline + ChatTimelineItem.Message(
                                ChatMessage(
                                    id = messageId,
                                    role = "user",
                                    text = event.stringOrNull("text").orEmpty(),
                                    createdAt = eventTimestamp(event),
                                    seq = seq,
                                    turnId = turnId,
                                    attachments = liveAttachments,
                                ),
                            ),
                        )
                    }
                }
            }
            "assistant.message" -> {
                val data = event.objectOrNull("data")
                val text = event.stringOrNull("text") ?: data?.stringOrNull("text").orEmpty()
                val reasoning = (event.stringOrNull("reasoning") ?: data?.stringOrNull("reasoning"))
                    ?.takeIf { it.isNotEmpty() }
                val usage = parseAssistantUsage(event["usage"] ?: data?.get("usage"))
                val ts = eventTimestamp(event)
                val parsedToolCalls = parseToolCalls(event["tool_calls"] ?: data?.get("tool_calls"))
                parsedToolCalls.forEach { (callId, info) ->
                    if (knownToolCalls[callId]?.args.isNullOrBlank()) {
                        rememberToolCall(callId, info.name, info.args)
                    } else {
                        rememberToolCall(callId, info.name, null)
                    }
                    // Authoritative args supersede any streamed
                    // `tool.arguments_delta` preview row for this call.
                    if (info.args.isNotBlank()) {
                        _state.update { state ->
                            val index = state.timeline.indexOfFirst {
                                it is ChatTimelineItem.Tool && it.tool.id == callId
                            }
                            if (index < 0) {
                                state
                            } else {
                                val tool = (state.timeline[index] as ChatTimelineItem.Tool).tool
                                state.copy(
                                    timeline = state.timeline.mapIndexed { i, entry ->
                                        if (i == index) {
                                            ChatTimelineItem.Tool(
                                                tool.copy(
                                                    name = info.name,
                                                    args = info.args,
                                                    argsSummary = toolArgsSummary(info.args, info.name),
                                                    argsPreview = "",
                                                ),
                                            )
                                        } else {
                                            entry
                                        }
                                    },
                                )
                            }
                        }
                    }
                }
                // Pre-id streamed fragments for this turn are superseded
                // by the complete calls above.
                val messageTurnId = event.stringOrNull("turn_id").orEmpty()
                if (messageTurnId.isNotEmpty()) {
                    pendingPartialArgs.keys.removeAll { it.startsWith("$messageTurnId|") }
                }
                val messageId = currentAssistantMessageId
                val assistantSeq = event.longOrNull("seq")
                val fallbackMessageId = UUID.randomUUID().toString()
                if (messageId != null) {
                    _state.update { state ->
                        val index = state.timeline.indexOfFirst {
                            it is ChatTimelineItem.Message && it.message.id == messageId
                        }
                        if (index < 0) {
                            if (text.isEmpty() && reasoning.isNullOrEmpty()) return@update state
                            return@update state.copy(
                                timeline = state.timeline + ChatTimelineItem.Message(
                                    ChatMessage(
                                        id = fallbackMessageId,
                                        role = "assistant",
                                        text = text,
                                        thinking = reasoning.orEmpty(),
                                        streaming = false,
                                        tokensIn = usage?.inputTokens,
                                        tokensOut = usage?.outputTokens,
                                        cacheRead = usage?.cacheReadTokens,
                                        cacheWrite = usage?.cacheWriteTokens,
                                        ttftMs = usage?.ttftMs,
                                        durationMs = usage?.durationMs,
                                        cost = usage?.cost,
                                        premiumRequests = usage?.premiumRequests,
                                        createdAt = ts ?: nowMs(),
                                        seq = assistantSeq,
                                        turnId = event.stringOrNull("turn_id").orEmpty(),
                                    ),
                                ),
                            )
                        }
                        val updated = state.timeline.toMutableList()
                        val entry = updated[index] as ChatTimelineItem.Message
                        updated[index] = entry.copy(
                            message = entry.message.copy(
                                text = text,
                                thinking = reasoning.orEmpty(),
                                streaming = false,
                                tokensIn = usage?.inputTokens ?: entry.message.tokensIn,
                                tokensOut = usage?.outputTokens ?: entry.message.tokensOut,
                                cacheRead = usage?.cacheReadTokens ?: entry.message.cacheRead,
                                cacheWrite = usage?.cacheWriteTokens ?: entry.message.cacheWrite,
                                ttftMs = usage?.ttftMs ?: entry.message.ttftMs,
                                durationMs = usage?.durationMs ?: entry.message.durationMs,
                                cost = usage?.cost ?: entry.message.cost,
                                premiumRequests = usage?.premiumRequests ?: entry.message.premiumRequests,
                                createdAt = ts ?: entry.message.createdAt ?: nowMs(),
                                seq = assistantSeq ?: entry.message.seq,
                                turnId = entry.message.turnId.ifBlank { event.stringOrNull("turn_id").orEmpty() },
                            ),
                        )
                        state.copy(timeline = updated)
                    }
                } else if (text.isNotEmpty() || !reasoning.isNullOrEmpty()) {
                    _state.update { state ->
                        state.copy(
                            timeline = state.timeline + ChatTimelineItem.Message(
                                ChatMessage(
                                    id = fallbackMessageId,
                                    role = "assistant",
                                    text = text,
                                    thinking = reasoning.orEmpty(),
                                    streaming = false,
                                    tokensIn = usage?.inputTokens,
                                    tokensOut = usage?.outputTokens,
                                    cacheRead = usage?.cacheReadTokens,
                                    cacheWrite = usage?.cacheWriteTokens,
                                    ttftMs = usage?.ttftMs,
                                    durationMs = usage?.durationMs,
                                    model = (data?.stringOrNull("model") ?: event.stringOrNull("model"))
                                        ?.takeIf { it.isNotBlank() },
                                    cost = usage?.cost,
                                    premiumRequests = usage?.premiumRequests,
                                    createdAt = ts ?: nowMs(),
                                    seq = assistantSeq,
                                    turnId = event.stringOrNull("turn_id").orEmpty(),
                                ),
                            ),
                        )
                    }
                }
                if (assistantSeq != null) {
                    // The branch taken above decides which id landed in the
                    // timeline; record both candidates (an unused key is inert).
                    messageSeqById[fallbackMessageId] = assistantSeq
                    messageId?.let { messageSeqById[it] = assistantSeq }
                }
                _state.update { state ->
                    state.sessionStats?.let { stats ->
                        var next = stats.copy(
                            assistantMessages = stats.assistantMessages + 1,
                            toolCalls = stats.toolCalls + parsedToolCalls.size,
                        )
                        if (usage != null) {
                            next = next.copy(
                                tokensIn = addOptionalTokens(next.tokensIn, usage.inputTokens),
                                tokensOut = addOptionalTokens(next.tokensOut, usage.outputTokens),
                                cacheReadTokens = addOptionalTokens(
                                    next.cacheReadTokens,
                                    usage.cacheReadTokens,
                                ),
                                cacheWriteTokens = addOptionalTokens(
                                    next.cacheWriteTokens,
                                    usage.cacheWriteTokens,
                                ),
                                reasoningTokens = addOptionalTokens(next.reasoningTokens, usage.reasoningTokens),
                            )
                        }
                        state.copy(sessionStats = next)
                    } ?: state
                }
                val contextObj = event.objectOrNull("context")
                if (contextObj != null) {
                    val percent = contextObj.longOrNull("percent")?.toInt()
                    _state.update { it.copy(contextPercent = percent) }
                }
                currentAssistantMessageId = null
            }
            "tool.started" -> {
                val callId = eventCallId(event) ?: return false
                val name = event.stringOrNull("name")?.takeIf { it.isNotBlank() } ?: "tool"
                val eventArgs = event["arguments"]?.let { if (it is kotlinx.serialization.json.JsonNull) "" else it.toString() }.orEmpty()
                rememberToolCall(callId, name, eventArgs.takeIf { it.isNotBlank() })
                val args = eventArgs.ifBlank { knownToolCalls[callId]?.args.orEmpty() }
                val eventSummary = event.stringOrNull("args_summary").orEmpty()
                val startedAt = eventTimestamp(event) ?: nowMs()
                _state.update { state ->
                    val tool = ToolRun(
                        id = callId,
                        name = name,
                        args = args,
                        argsSummary = eventSummary.ifBlank { toolArgsSummary(args, name) },
                        output = "",
                        running = true,
                        isError = false,
                        truncated = false,
                        createdAt = startedAt,
                        startedAt = startedAt,
                    )
                    state.copy(timeline = upsertTool(state.timeline, tool))
                }
            }
            "tool.update" -> {
                // Live delta chunk from a still-running tool (engine
                // `tool.update`, emitted between tool.started and the
                // durable tool.result): append keyed by call_id onto
                // the running row. Updates for unknown/finished calls
                // are dropped — final output on tool.result supersedes
                // and clears partialOutput. The row lookup (not arrival
                // order) is what makes this safe if updates for
                // concurrent calls interleave.
                val callId = eventCallId(event) ?: return false
                val text = event.stringOrNull("text").orEmpty()
                if (text.isEmpty()) return false
                _state.update { state ->
                    val index = state.timeline.indexOfFirst {
                        it is ChatTimelineItem.Tool && it.tool.id == callId
                    }
                    if (index < 0) {
                        state
                    } else {
                        val tool = (state.timeline[index] as ChatTimelineItem.Tool).tool
                        if (!tool.running) {
                            state
                        } else {
                            val combined = tool.partialOutput + text
                            val capped = if (combined.length <= MAX_PARTIAL_OUTPUT_CHARS) {
                                combined
                            } else {
                                val tail = combined.takeLast(MAX_PARTIAL_OUTPUT_CHARS)
                                if (tail.isNotEmpty() && tail[0].code in 0xDC00..0xDFFF) tail.substring(1) else tail
                            }
                            state.copy(
                                timeline = state.timeline.mapIndexed { i, entry ->
                                    if (i == index) {
                                        ChatTimelineItem.Tool(tool.copy(partialOutput = capped))
                                    } else {
                                        entry
                                    }
                                },
                            )
                        }
                    }
                }
            }
            "tool.arguments_delta" -> {
                // Ephemeral streamed-arguments preview (engine
                // `tool.arguments_delta`, emitted while the model is
                // still streaming the call, before assistant.message /
                // tool.started): accumulate the raw fragment tail keyed
                // by call_id onto a running row created here, so a long
                // streamed edit/write shows a growing preview before
                // completion. Fragments arriving before the provider
                // identity resolves (no call_id yet) are buffered by
                // turn|attempt|slot and seed the row when the id lands;
                // if it never lands, assistant.message/tool.started
                // supersede the buffer. Principle from OMP TS streaming
                // tool previews (__partialJson stash; unbalanced-removal
                // stripping in the card layer). The durable
                // assistant.message args / tool.started / tool.result
                // stay authoritative and clear the preview.
                val turnId = event.stringOrNull("turn_id").orEmpty()
                val slot = event.longOrNull("slot") ?: 0L
                val attempt = event.longOrNull("attempt") ?: 0L
                val fragment = event.stringOrNull("arguments_delta").orEmpty()
                val callId = event.stringOrNull("call_id")?.takeIf { it.isNotBlank() }
                val name = event.stringOrNull("name")?.takeIf { it.isNotBlank() }
                if (fragment.isEmpty() && callId == null) return false
                val key = "$turnId|$attempt|$slot"
                if (callId == null) {
                    if (fragment.isNotEmpty()) {
                        pendingPartialArgs[key] = capTail(
                            pendingPartialArgs[key].orEmpty() + fragment,
                            MAX_ARGS_PREVIEW_CHARS,
                        )
                    }
                    return true
                }
                val seeded = pendingPartialArgs.remove(key).orEmpty()
                rememberToolCall(callId, name)
                _state.update { state ->
                    val index = state.timeline.indexOfFirst {
                        it is ChatTimelineItem.Tool && it.tool.id == callId
                    }
                    if (index >= 0) {
                        val tool = (state.timeline[index] as ChatTimelineItem.Tool).tool
                        if (!tool.running || tool.args.isNotBlank()) {
                            // Finished, or authoritative args already
                            // landed (assistant.message/tool.started):
                            // the preview is superseded.
                            state
                        } else {
                            val preview = capTail(
                                tool.argsPreview + seeded + fragment,
                                MAX_ARGS_PREVIEW_CHARS,
                            )
                            state.copy(
                                timeline = state.timeline.mapIndexed { i, entry ->
                                    if (i == index) {
                                        ChatTimelineItem.Tool(
                                            tool.copy(
                                                name = name ?: tool.name,
                                                argsPreview = preview,
                                            ),
                                        )
                                    } else {
                                        entry
                                    }
                                },
                            )
                        }
                    } else {
                        val preview = capTail(seeded + fragment, MAX_ARGS_PREVIEW_CHARS)
                        // Identity-only first chunk (empty/blank fragment):
                        // don't create a row yet — a later fragment creates
                        // it, and if none arrives no phantom spinner row
                        // survives a failed/cancelled turn.
                        if (preview.isBlank()) {
                            state
                        } else {
                            val now = nowMs()
                            val tool = ToolRun(
                                id = callId,
                                name = name ?: "tool",
                                args = "",
                                argsPreview = preview,
                                running = true,
                                createdAt = now,
                                startedAt = now,
                            )
                            state.copy(timeline = state.timeline + ChatTimelineItem.Tool(tool))
                        }
                    }
                }
            }
            "tool.result" -> {
                val callId = eventCallId(event) ?: return false
                val ok = event.boolOrNull("ok") == true
                val truncated = event.boolOrNull("truncated") == true
                val editContextBefore = event.stringOrNull("edit_context_before").orEmpty()
                val editContextAfter = event.stringOrNull("edit_context_after").orEmpty()
                val detailsJson = event.objectOrNull("details")?.toString().orEmpty()
                val content = event.stringOrNull("content")
                val error = event.objectOrNull("error")
                val errorCode = error?.stringOrNull("code").orEmpty()
                val text = toolResultText(ok, content, error)
                val ts = eventTimestamp(event)
                val durationMs = event.longOrNull("duration_ms")
                val known = knownToolCalls[callId]
                if (!ok) {
                    Log.w(TAG, "tool.result failed tool=${known?.name.orEmpty()} call_id=$callId")
                }
                _state.update { state ->
                    state.sessionStats?.let { stats ->
                        state.copy(
                            sessionStats = stats.copy(
                                toolResults = stats.toolResults + 1,
                                toolErrors = stats.toolErrors + if (ok) 0 else 1,
                            ),
                        )
                    } ?: state
                }
                askCoordinator.onToolResult(callId)
                _state.update { state ->
                    val existing = state.timeline
                        .filterIsInstance<ChatTimelineItem.Tool>()
                        .firstOrNull { it.tool.id == callId }
                        ?.tool
                    val tool = if (existing != null) {
                        val name = existing.name.takeIf { it.isNotBlank() } ?: known?.name ?: "tool"
                        val args = existing.args.ifBlank { known?.args.orEmpty() }
                        val argsSummary = if (args == existing.args && existing.argsSummary.isNotBlank()) {
                            existing.argsSummary
                        } else {
                            toolArgsSummary(args, name)
                        }
                        existing.copy(
                            name = name,
                            args = args,
                            argsSummary = argsSummary,
                            output = text,
                            partialOutput = "",
                            running = false,
                            isError = !ok,
                            truncated = truncated,
                            // Preserve the start instant (was overwritten with
                            // the result ts, destroying elapsed time).
                            createdAt = existing.createdAt ?: existing.startedAt ?: ts ?: nowMs(),
                            startedAt = existing.startedAt ?: existing.createdAt,
                            finishedAt = ts
                                ?: durationMs?.let { d ->
                                    (existing.startedAt ?: existing.createdAt)?.plus(d)
                                }
                                ?: nowMs(),
                            editContextBefore = editContextBefore,
                            editContextAfter = editContextAfter,
                            detailsJson = detailsJson.ifBlank { existing.detailsJson },
                            errorCode = errorCode.ifBlank { existing.errorCode },
                            argsPreview = "",
                        )
                    } else {
                        orphanToolResultRun(
                            callId = callId,
                            knownName = known?.name,
                            knownArgs = known?.args.orEmpty(),
                            ok = ok,
                            truncated = truncated,
                            text = text,
                            errorCode = errorCode,
                            detailsJson = detailsJson,
                            editContextBefore = editContextBefore,
                            editContextAfter = editContextAfter,
                            ts = ts,
                            durationMs = durationMs,
                            fallbackTs = nowMs(),
                        )
                    }
                    val effectiveApprovals = state.pendingApprovals.ifEmpty { listOfNotNull(state.approval) }
                    val remainingApprovals = removeApprovalsForCall(effectiveApprovals, callId)
                    val headRemoved = remainingApprovals.firstOrNull()?.requestId != effectiveApprovals.firstOrNull()?.requestId
                    state.copy(
                        timeline = upsertTool(state.timeline, tool),
                        pendingApprovals = remainingApprovals,
                        approval = remainingApprovals.firstOrNull(),
                        approvalSubmitting = if (headRemoved) false else state.approvalSubmitting,
                        ask = if (state.ask?.callId == callId) null else state.ask,
                        askSubmitting = if (state.ask?.callId == callId) false else state.askSubmitting,
                    )
                }
            }
            "approval.requested" -> askCoordinator.onApprovalRequested(event)
            "ask.requested" -> askCoordinator.onAskRequested(event)
            "turn.finished" -> {
                // Turn finished supersedes any in-flight ask response:
                // a late failure must not resurrect the ask here.
                askCoordinator.invalidateAsk()
                val status = event.stringOrNull("status") ?: "completed"
                val error = event.objectOrNull("error")
                val reason = event.stringOrNull("reason")
                if (status == "failed") {
                    val errorMessage = error?.stringOrNull("message") ?: error?.stringOrNull("code")
                    Log.e(TAG, "turn.finished failed status=$status error=${errorMessage.orEmpty()} reason=${reason.orEmpty()}")
                } else if (status == "cancelled" || status == "interrupted") {
                    Log.w(TAG, "turn.finished $status status=$status reason=${reason.orEmpty()}")
                }
                activeTurnStarted = false
                currentAssistantMessageId = null
                pendingPartialArgs.clear()
                val noticeCreatedAt = eventTimestamp(event) ?: nowMs()
                _state.update { state ->
                    val notice = turnNotice(
                        status = status,
                        error = error,
                        reason = reason,
                        id = UUID.randomUUID().toString(),
                        createdAt = noticeCreatedAt,
                    )
                    // A still-streaming bubble was never finalized (failed,
                    // cancelled, or empty turn after retries): drop the
                    // unjournaled partial instead of freezing it on screen.
                    // Same for a preview-only tool row (streamed arguments
                    // but no authoritative args/result ever landed).
                    val withoutPreview = state.timeline.filterNot { entry ->
                        entry is ChatTimelineItem.Tool &&
                            entry.tool.running &&
                            entry.tool.args.isBlank() &&
                            entry.tool.argsPreview.isNotBlank()
                    }
                    val withoutPartial = dropUnfinalizedStreaming(withoutPreview)
                    val finalized = finishStreaming(withoutPartial)
                    val nextTimeline = if (notice != null) {
                        finalized + ChatTimelineItem.Message(notice)
                    } else {
                        finalized
                    }
                    state.copy(
                        running = false,
                        cancelling = false,
                        phase = when (status.lowercase()) {
                            "completed" -> UiPhase.Completed
                            "cancelled", "canceled", "interrupted" -> UiPhase.Cancelled
                            "failed" -> UiPhase.Error
                            else -> UiPhase.Ready
                        },
                        approval = null,
                        pendingApprovals = emptyList(),
                        approvalReceipt = null,
                        approvalSubmitting = false,
                        ask = if (status.equals("cancelled", true) || status.equals("canceled", true) ||
                            status.equals("interrupted", true)
                        ) {
                            state.ask?.copy(cancelled = true)
                        } else {
                            null
                        },
                        askSubmitting = false,
                        timeline = nextTimeline,
                        rateLimitRetryAfterMs = if (status.equals("failed", ignoreCase = true)) {
                            error?.longOrNull("retry_after_ms")?.takeIf { it > 0L }
                        } else {
                            null
                        },
                        rateLimitDeadlineMs = if (status.equals("failed", ignoreCase = true)) {
                            error?.longOrNull("retry_after_ms")?.takeIf { it > 0L }
                                // Anchor to local receipt time: server ts vs
                                // device clock skew must not expire/inflate it.
                                ?.let { nowMs() + it }
                        } else {
                            null
                        },
                    )
                }
                // Cancel clears the engine queue server-side (abort-drop):
                // reconcile chips against queue.list (source of truth) and
                // restore dropped texts to the draft.
                if (status.equals("cancelled", ignoreCase = true) ||
                    status.equals("canceled", ignoreCase = true) ||
                    status.equals("interrupted", ignoreCase = true)
                ) {
                    reconcileQueuedPromptsAfterCancel()
                }
            }
            "session.renamed" -> {
                // Durable rename: refresh the sessions-list title from the
                // event (queued mid-turn renames land here after the turn;
                // idle renames already set it optimistically — same value).
                val renamedSessionId = eventSession
                val newTitle = event.stringOrNull("title")
                if (renamedSessionId != null && newTitle != null) {
                    _state.update { state ->
                        state.copy(
                            sessions = state.sessions.map { session ->
                                if (session.id == renamedSessionId) {
                                    session.copy(title = newTitle)
                                } else {
                                    session
                                }
                            },
                        )
                    }
                }
            }
            "session.rewound" -> {
                // Journal truncated before target_seq (running turn was
                // cancelled first). The authoritative timeline + watermark
                // reset arrive via the session.open reload in
                // rewindFromMessage; here just clear transient turn state
                // so the UI unblocks if the live event is polled first.
                // Timeline truncation itself is NOT done locally (tool/
                // notice rows carry no reliable seq to cut on).
                activeTurnStarted = false
                currentAssistantMessageId = null
                pendingPartialArgs.clear()
                askCoordinator.invalidateAsk()
                _state.update {
                    it.copy(
                        running = false,
                        cancelling = false,
                        queuedPrompts = emptyList(),
                        approval = null,
                        pendingApprovals = emptyList(),
                        approvalReceipt = null,
                        approvalSubmitting = false,
                        ask = null,
                        askSubmitting = false,
                        phase = UiPhase.Ready,
                    )
                }
            }
            "session.compacted" -> {
                val note = compactionNote(
                    tokensBefore = event.longOrNull("tokens_before"),
                    tokensAfter = event.longOrNull("tokens_after"),
                    id = UUID.randomUUID().toString(),
                    createdAt = eventTimestamp(event) ?: nowMs(),
                )
                _state.update { state ->
                    state.copy(timeline = state.timeline + ChatTimelineItem.Message(note))
                }
                // Compacted percent drops now, not on the next reply.
                val percent = event.objectOrNull("context")?.longOrNull("percent")?.toInt()
                if (percent != null) {
                    _state.update { it.copy(contextPercent = percent) }
                }
            }
            else -> {
                // Unknown/future event type: ignore rendering. A durable
                // kind (carries seq) unknown to this build is NOT marked
                // seen above (acceptDurableEvent is gated by
                // isDurableEventType), but it still needs a branch here,
                // in replayTimeline, and in isDurableEventType before the
                // new kind ships - otherwise it stays invisible.
                Log.w(TAG, "applyEvent: unknown event type=$type seq=${event.longOrNull("seq")} ignored")
                return false
            }
        }
        return true
    }

    /** Tail-cap for streamed preview buffers: keeps at most [max]
     *  chars, dropping a leading lone surrogate left by the cut. */
    private fun capTail(text: String, max: Int): String {
        if (text.length <= max) return text
        val tail = text.takeLast(max)
        return if (tail.isNotEmpty() && tail[0].code in 0xDC00..0xDFFF) tail.substring(1) else tail
    }

    private fun rememberToolCall(callId: String, name: String?, args: String? = null) {
        if (callId.isBlank()) return
        val existing = knownToolCalls[callId]
        val resolvedName = name?.takeIf { it.isNotBlank() }
            ?: existing?.name?.takeIf { it.isNotBlank() }
            ?: "tool"
        val resolvedArgs = args?.takeIf { it.isNotBlank() } ?: existing?.args.orEmpty()
        knownToolCalls[callId] = ToolCallInfo(resolvedName, resolvedArgs)
    }


    private fun parseToolCalls(element: JsonElement?): Map<String, ToolCallInfo> {
        val array = element as? JsonArray ?: return emptyMap()
        val result = linkedMapOf<String, ToolCallInfo>()
        array.forEach { item ->
            val obj = item as? JsonObject ?: return@forEach
            val callId = obj.stringOrNull("id")?.takeIf { it.isNotBlank() } ?: return@forEach
            val name = obj.stringOrNull("name")?.takeIf { it.isNotBlank() } ?: "tool"
            val args = when (val arguments = obj["arguments"]) {
                null -> ""
                is JsonPrimitive -> arguments.contentOrNull.orEmpty()
                else -> arguments.toString()
            }
            result[callId] = ToolCallInfo(name, args)
        }
        return result
    }

    private fun upsertTool(timeline: List<ChatTimelineItem>, tool: ToolRun): List<ChatTimelineItem> {
        val index = timeline.indexOfFirst { it is ChatTimelineItem.Tool && it.tool.id == tool.id }
        if (index < 0) return timeline + ChatTimelineItem.Tool(tool)
        return timeline.mapIndexed { i, entry ->
            if (i == index) ChatTimelineItem.Tool(tool) else entry
        }
    }

    private fun finishStreaming(timeline: List<ChatTimelineItem>): List<ChatTimelineItem> =
        timeline.map { entry ->
            if (entry is ChatTimelineItem.Message && entry.message.streaming) {
                entry.copy(message = entry.message.copy(streaming = false))
            } else {
                entry
            }
        }

    private fun dropUnfinalizedStreaming(timeline: List<ChatTimelineItem>): List<ChatTimelineItem> =
        timeline.filterNot { entry ->
            entry is ChatTimelineItem.Message && entry.message.streaming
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
        val error = response.objectOrNull("error") ?: return "request failed".also {
            Log.e(TAG, "request failed: $it")
        }
        val code = error.stringOrNull("code")
        val message = error.stringOrNull("message")
        val result = listOfNotNull(code, message).joinToString(": ").ifBlank { "request failed" }
        Log.e(TAG, "request failed: $result")
        return result
    }

    private fun responseErrorCode(response: JsonObject): String? =
        response.objectOrNull("error")?.stringOrNull("code")

    private data class ToolCallInfo(
        val name: String,
        val args: String,
    )

    companion object {
        private const val POLL_INTERVAL_MS = 120L
        private const val POLL_INTERVAL_IDLE_MS = 400L
        private const val POLL_INTERVAL_BACKGROUND_MS = 1000L
        private const val OVERFLOW_STALE_RUNNING_QUIET_MS = 30_000L
        private const val SESSION_STATUS_PROBE_TIMEOUT_MS = 5_000L
        private const val MAX_ROUTER_POLLS = 30
        private const val ROUTER_POLL_INTERVAL_MS = 500L
        private const val NO_MODELS_ERROR = "router returned no models"
        private const val MAX_QUOTE_CHARS = 2000
        private const val MAX_PARTIAL_OUTPUT_CHARS = 32_768
        private const val MAX_ARGS_PREVIEW_CHARS = 8_192
        private const val TAG = "AragentAgent"

        fun factory(context: Context): ViewModelProvider.Factory =
            object : ViewModelProvider.Factory {
                @Suppress("UNCHECKED_CAST")
                override fun <T : ViewModel> create(modelClass: Class<T>): T {
                    return AgentChatViewModel(AndroidAgentRuntime(context)) as T
                }
            }
    }
}

internal const val MAX_ARGS_SUMMARY_CHARS = 80

internal fun toolResultText(ok: Boolean, content: String?, error: JsonObject?): String {
    if (ok) return content.orEmpty().ifBlank { "ok" }
    val code = error?.stringOrNull("code")
    val message = error?.stringOrNull("message")
    return listOfNotNull(code, message, content).joinToString(": ").ifBlank { "tool failed" }
}

private val whitespaceRunRegex = Regex("\\s+")

internal fun toolArgsSummary(args: String, fallback: String): String {
    val compact = args.trim().replace(whitespaceRunRegex, " ")
    if (compact.isEmpty()) return fallback
    return if (compact.length <= MAX_ARGS_SUMMARY_CHARS) {
        compact
    } else {
        compact.take(MAX_ARGS_SUMMARY_CHARS - 1) + "…"
    }
}

/** True for the bridge's ephemeral overflow marker (no seq/session): its
 *  dropped events are unrecoverable from the channel, so the caller resyncs
 *  the session instead of rendering or watermarking the marker. */
internal fun isBridgeOverflowEvent(event: JsonObject): Boolean = event.stringOrNull("type") == "bridge.overflow"

/** [events] minus any bridge overflow markers, paired with whether any were
 *  present. Returns the input list unchanged when the batch is marker-free. */
internal fun stripBridgeOverflowMarkers(events: List<JsonObject>): Pair<List<JsonObject>, Boolean> {
    if (events.none(::isBridgeOverflowEvent)) return events to false
    return events.filterNot(::isBridgeOverflowEvent) to true
}

/** Parses the session.status result's `running` flag: null when the
 *  result is missing or `running` is not a JSON boolean — inconclusive,
 *  never treated as stale. */
internal fun parseSessionStatusRunning(result: JsonObject?): Boolean? =
    strictBooleanField(result, "running")

/** Strict JSON boolean field: missing, null, or string-encoded
 *  `"true"`/`"false"` yields null so a malformed signal cannot
 *  confirm a stale turn. */
private fun strictBooleanField(result: JsonObject?, key: String): Boolean? {
    val value = result?.get(key) as? JsonPrimitive ?: return null
    if (value.isString) return null
    return value.booleanOrNull
}

/** True only when the session.status result explicitly reports both
 *  `active` and `matched` as JSON booleans true: the probed session is
 *  the engine's active session and its actor answered. Missing,
 *  false, or string-typed fields are inconclusive (an older engine
 *  without the signal never confirms staleness). */
internal fun sessionStatusActiveMatch(result: JsonObject?): Boolean =
    strictBooleanField(result, "active") == true &&
        strictBooleanField(result, "matched") == true

/** Stale-running confirmation from a session.status result: an
 *  active, matched actor reporting `running=false`. A plain
 *  `running=false` without the active/match signal (mismatched or
 *  no active session, unanswered actor, older engine) is
 *  inconclusive, never stale. */
internal fun sessionStatusConfirmsStale(result: JsonObject?): Boolean =
    sessionStatusActiveMatch(result) && parseSessionStatusRunning(result) == false

/** Pure assistant-delta fence: a delta is accepted only for the
 *  active session while its turn is running and started. Extracted
 *  from `canAcceptAssistantDelta` so the acceptance classes are
 *  unit-testable without a ViewModel. */
internal fun deltaFenceAccepts(
    eventSessionId: String?,
    activeSessionId: String?,
    running: Boolean,
    activeTurnStarted: Boolean,
): Boolean =
    activeSessionId != null &&
        running &&
        activeTurnStarted &&
        eventSessionId == activeSessionId

/** Pure session/suppression guard for non-delta live events:
 *  ignored when suppressed, or when the event names a session other
 *  than the active one. Session-less events are applyable to the
 *  active session (not ignored) unless suppressed. */
internal fun eventSessionIgnored(
    eventSessionId: String?,
    activeSessionId: String?,
    suppressed: Boolean,
): Boolean =
    suppressed || (eventSessionId != null && eventSessionId != activeSessionId)

/** Pure duplicate-seq check for durable live events: a seq at or
 *  below the replay watermark was already applied; a missing seq is
 *  never ignored by the watermark. */
internal fun durableSeqIgnored(seq: Long?, lastReplayedSeq: Long): Boolean =
    seq != null && seq <= lastReplayedSeq

/** Non-blank `call_id` of a tool event, or null (event ignored by
 *  its branch) when missing/blank. */
internal fun eventCallId(event: JsonObject): String? =
    event.stringOrNull("call_id")?.takeIf { it.isNotBlank() }

/** Overflow stale-running probe gate: both quiet windows must have
 *  elapsed — no accepted live event and no overflow probe/marker
 *  within [quietMs]. A marker receipt stamps [lastProbeMs] (see the
 *  poll loop), so repeated markers keep deferring the probe by a
 *  full window instead of probing on every poll, without the
 *  marker itself counting as accepted-event liveness. */
internal fun overflowProbeEligible(
    nowMs: Long,
    lastLiveEventMs: Long,
    lastProbeMs: Long,
    quietMs: Long,
): Boolean =
    nowMs - lastLiveEventMs >= quietMs && nowMs - lastProbeMs >= quietMs

/** Maps one engine snapshot `tool` row; null when `call_id` is blank.
 *  [fallbackTs] supplies createdAt when the row carries no `ts`. */
internal fun snapshotToolRun(item: JsonObject, ts: Long?, fallbackTs: Long): ToolRun? {
    val callId = item.stringOrNull("call_id")?.takeIf { it.isNotBlank() } ?: return null
    val name = item.stringOrNull("name")?.takeIf { it.isNotBlank() } ?: "tool"
    val args = item["arguments"]?.let { if (it is kotlinx.serialization.json.JsonNull) "" else it.toString() }.orEmpty()
    val finished = item.boolOrNull("finished") == true
    val ok = item.boolOrNull("ok") == true
    val error = item.objectOrNull("error")
    return if (finished) {
        ToolRun(
            id = callId,
            name = name,
            args = args,
            argsSummary = toolArgsSummary(args, name),
            output = toolResultText(ok, item.stringOrNull("content"), error),
            running = false,
            isError = !ok,
            truncated = item.boolOrNull("truncated") == true,
            createdAt = ts ?: fallbackTs,
            // Snapshot `ts` is the call-site instant;
            // `finished_at` (additive engine field) the result.
            startedAt = ts,
            // Additive engine field; absent on interrupted
            // rows — fall back to call ts so duration
            // arithmetic still yields a span.
            finishedAt = item.longOrNull("finished_at") ?: ts,
            editContextBefore = item.stringOrNull("edit_context_before").orEmpty(),
            editContextAfter = item.stringOrNull("edit_context_after").orEmpty(),
            detailsJson = item.objectOrNull("details")?.toString().orEmpty(),
            errorCode = error?.stringOrNull("code").orEmpty(),
        )
    } else {
        ToolRun(
            id = callId,
            name = name,
            args = args,
            argsSummary = toolArgsSummary(args, name),
            // Unfinished snapshot row: no invented
            // "interrupted: <callId>" output text.
            // finishedAt = call ts keeps span
            // arithmetic defined; the pill guard
            // suppresses the resulting 0ms span.
            output = "",
            running = false,
            isError = true,
            truncated = false,
            createdAt = ts ?: fallbackTs,
            startedAt = ts,
            finishedAt = ts,
            errorCode = "Cancelled",
        )
    }
}

/** Live `tool.result` with no prior row/`tool.started`: no start
 *  instant exists, so startedAt stays null and createdAt/finishedAt
 *  both collapse to the result ts (or [fallbackTs]). */
internal fun orphanToolResultRun(
    callId: String,
    knownName: String?,
    knownArgs: String,
    ok: Boolean,
    truncated: Boolean,
    text: String,
    errorCode: String,
    detailsJson: String,
    editContextBefore: String,
    editContextAfter: String,
    ts: Long?,
    fallbackTs: Long,
    durationMs: Long? = null,
): ToolRun {
    val name = knownName?.takeIf { it.isNotBlank() } ?: "tool"
    val finishedAt = ts ?: fallbackTs
    val startedAt = durationMs?.let { (finishedAt - it).takeIf { d -> d > 0L } }
    return ToolRun(
        id = callId,
        name = name,
        args = knownArgs,
        argsSummary = toolArgsSummary(knownArgs, name),
        output = text,
        running = false,
        isError = !ok,
        truncated = truncated,
        createdAt = finishedAt,
        startedAt = startedAt,
        finishedAt = finishedAt,
        editContextBefore = editContextBefore,
        editContextAfter = editContextAfter,
        detailsJson = detailsJson,
        errorCode = errorCode,
    )
}

/** Assistant-delta append: creates the streaming bubble (id from
 *  [newId]) when [existingId] is null, else appends to that message.
 *  Returns the new timeline and the id in use. */
internal fun appendedAssistantDelta(
    timeline: List<ChatTimelineItem>,
    existingId: String?,
    delta: String,
    fallbackTs: Long,
    newId: () -> String = { UUID.randomUUID().toString() },
): Pair<List<ChatTimelineItem>, String> {
    if (existingId == null) {
        val id = newId()
        val message = ChatMessage(
            id = id,
            role = "assistant",
            text = delta,
            streaming = true,
            createdAt = fallbackTs,
        )
        return (timeline + ChatTimelineItem.Message(message)) to id
    }
    val index = timeline.indexOfFirst {
        it is ChatTimelineItem.Message && it.message.id == existingId
    }
    if (index < 0) return timeline to existingId
    val updated = timeline.toMutableList()
    val entry = updated[index] as ChatTimelineItem.Message
    updated[index] = entry.copy(
        message = entry.message.copy(
            text = entry.message.text + delta,
            streaming = true,
        ),
    )
    return updated to existingId
}

/** Sentinel the engine's snapshot parcel-budget elision substitutes
 *  for an attachment payload (`ELIDED_ATTACHMENT_DATA` in
 *  `domain.rs`): the `blob:` prefix is never valid base64, and the
 *  parser maps it to empty data while keeping the attachment shell,
 *  so thumbnails render their placeholder instead of attempting a
 *  bogus decode. Empty/missing data still skips the entry entirely. */
internal const val ELIDED_ATTACHMENT_DATA = "blob:elided"

internal fun parseAttachmentEntry(obj: JsonObject): UiAttachment? {
    val kind = obj.stringOrNull("kind")?.takeIf { it.isNotBlank() } ?: return null
    val mime = obj.stringOrNull("mime")?.takeIf { it.isNotBlank() } ?: return null
    val rawData = obj.stringOrNull("data_base64").orEmpty()
    if (rawData.isEmpty()) return null
    val data = if (rawData == ELIDED_ATTACHMENT_DATA) "" else rawData
    return UiAttachment(
        kind = kind,
        mime = mime,
        name = obj.stringOrNull("name").orEmpty(),
        dataBase64 = data,
    )
}

private fun JsonObject.validTimestampOrNull(key: String = "ts"): Long? =
    longOrNull(key)?.takeIf { it > 0L }

private fun eventTimestamp(event: JsonObject): Long? =
    event.validTimestampOrNull("ts")
        ?: event.objectOrNull("data")?.validTimestampOrNull("ts")

private fun nowMs(): Long = System.currentTimeMillis()

internal data class AssistantUsage(
    val inputTokens: Long? = null,
    val outputTokens: Long? = null,
    val cacheReadTokens: Long? = null,
    val cacheWriteTokens: Long? = null,
    val reasoningTokens: Long? = null,
    val ttftMs: Long? = null,
    val durationMs: Long? = null,
    val cost: Double? = null,
    val premiumRequests: Long? = null,
)

internal fun parseAssistantUsage(element: JsonElement?): AssistantUsage? {
    val usage = element as? JsonObject ?: return null
    return AssistantUsage(
        inputTokens = usage.longOrNull("input_tokens"),
        outputTokens = usage.longOrNull("output_tokens"),
        cacheReadTokens = usage.longOrNull("cache_read_tokens"),
        cacheWriteTokens = usage.longOrNull("cache_write_tokens"),
        reasoningTokens = usage.longOrNull("reasoning_tokens"),
        ttftMs = usage.longOrNull("ttft_ms") ?: usage.longOrNull("ttftMs"),
        durationMs = usage.longOrNull("duration_ms") ?: usage.longOrNull("durationMs"),
        cost = usage.doubleOrNull("cost"),
        premiumRequests = usage.longOrNull("premium_requests") ?: usage.longOrNull("premiumRequests"),
    )
}

private fun addOptionalTokens(current: Long?, delta: Long?): Long? =
    if (delta == null) current else (current ?: 0L) + delta

private data class SessionHeaderFields(
    val id: String,
    val workspace: String,
    val createdAt: Long?,
)

private fun parseSessionHeader(session: JsonObject?): SessionHeaderFields? {
    val header = session?.objectOrNull("header") ?: return null
    val id = header.stringOrNull("session_id")?.takeIf { it.isNotBlank() } ?: return null
    return SessionHeaderFields(
        id = id,
        workspace = header.stringOrNull("workspace").orEmpty(),
        createdAt = header.longOrNull("created_at"),
    )
}

/**
 * Natural (numeric-aware) model-id ordering for the picker: digit runs
 * compare by value, letters case-insensitively, so `model-2` sorts before
 * `model-10`. Equal numeric runs with different zero padding order by raw
 * run length; the final tiebreak is plain string order.
 */
internal fun naturalModelCompare(a: String, b: String): Int {
    var i = 0
    var j = 0
    while (i < a.length && j < b.length) {
        val ca = a[i]
        val cb = b[j]
        if ((ca in '0'..'9') && (cb in '0'..'9')) {
            var iEnd = i
            while (iEnd < a.length && a[iEnd] in '0'..'9') iEnd++
            var jEnd = j
            while (jEnd < b.length && b[jEnd] in '0'..'9') jEnd++
            val numA = a.substring(i, iEnd).trimStart('0')
            val numB = b.substring(j, jEnd).trimStart('0')
            if (numA.length != numB.length) return numA.length - numB.length
            val cmp = numA.compareTo(numB)
            if (cmp != 0) return cmp
            val lenCmp = (iEnd - i) - (jEnd - j)
            if (lenCmp != 0) return lenCmp
            i = iEnd
            j = jEnd
        } else {
            val cmp = ca.lowercaseChar().compareTo(cb.lowercaseChar())
            if (cmp != 0) return cmp
            i++
            j++
        }
    }
    if (i < a.length) return 1
    if (j < b.length) return -1
    return a.compareTo(b)
}
