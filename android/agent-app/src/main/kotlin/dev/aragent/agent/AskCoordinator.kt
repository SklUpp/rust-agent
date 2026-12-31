package dev.aragent.agent

import dev.aragent.core.diagnostics.DiagLog
import dev.aragent.core.json.boolOrNull
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.flow.updateAndGet
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject
import java.util.concurrent.atomic.AtomicInteger

/** 15s reply fence (opencode `permission/reply.rs` TIMEOUT_S=15): a
 *  blocking Binder request is not interruptible by coroutine cancel, so
 *  the fence invalidates the attempt token and the late reply is dropped
 *  instead of touching state or advancing the FIFO queue. */
internal const val RESPOND_TIMEOUT_MS = 15_000L

/** Outer guard for the host `session.status` reconciliation probe. */
internal const val RESPOND_STATUS_PROBE_TIMEOUT_MS = 5_000L

/** Synthetic error payload for a failed/timeout respond round-trip, so
 *  the existing responseError formatter and its diagnostics logging
 *  stay the single error surface. */
internal fun failureResponse(code: String, message: String): JsonObject =
    buildJsonObject {
        put("ok", false)
        putJsonObject("error") {
            put("code", code)
            put("message", message)
        }
    }

internal fun timeoutResponse(method: String): JsonObject =
    failureResponse("Timeout", "$method timed out after ${RESPOND_TIMEOUT_MS}ms")

internal fun failedResponse(method: String, failureMessage: String): JsonObject =
    failureResponse("Internal", "$method failed: $failureMessage")

/** Bounded non-destructive `session.status` probe used to reconcile a
 *  timed-out respond or restore missed gates. `null` means unknown
 *  (timeout, error, or malformed reply) — callers must leave state
 *  untouched. */
internal suspend fun probeSessionStatus(
    sessionId: String?,
    sendRequest: suspend (method: String, params: JsonObject) -> JsonObject,
): SessionStatusResult? {
    val response = if (sessionId.isNullOrBlank()) {
        null
    } else {
        withTimeoutOrNull(RESPOND_STATUS_PROBE_TIMEOUT_MS) {
            sendRequest("session.status", buildJsonObject { put("session_id", sessionId) })
        }
    }
    return if (response == null || response.boolOrNull("ok") != true) {
        null
    } else {
        response.resultOrNull<SessionStatusResult>()
    }
}

/** Monotonic respond attempt token: each launch claims a fresh token and
 *  only a current token may touch state. A timed-out attempt is invalidated,
 *  so a late reply from a still-blocked Binder thread is ignored (never
 *  dequeues/advances the FIFO queue, never clobbers a newer attempt or ask). */
internal class RespondAttemptTracker {
    private var sequence = 0L
    private val approvalAttempts = mutableMapOf<String, Long>()
    private val askAttempts = mutableMapOf<String, Long>()

    fun beginApprovalAttempt(requestId: String): Long {
        val token = ++sequence
        approvalAttempts[requestId] = token
        return token
    }

    fun endApprovalAttempt(requestId: String, token: Long): Boolean =
        if (approvalAttempts[requestId] != token) {
            false
        } else {
            approvalAttempts.remove(requestId)
            true
        }

    fun beginAskAttempt(requestId: String): Long {
        val token = ++sequence
        askAttempts[requestId] = token
        return token
    }

    fun endAskAttempt(requestId: String, token: Long): Boolean =
        if (askAttempts[requestId] != token) {
            false
        } else {
            askAttempts.remove(requestId)
            true
        }

    fun clearAsks() {
        askAttempts.clear()
    }
}

private data class AskResponseContext(
    val requestId: String,
    val restoreOnError: UiAsk?,
    val generation: Long,
    val sessionId: String?,
    val captureSession: Boolean,
    val suppressOutcome: Boolean,
)

/**
 * Approval / ask pending-state coordination (extracted from
 * [AgentChatViewModel], move-only).
 *
 * Owns the `approval.requested` / `ask.requested` event branches
 * (which populate the pending prompt in [AgentChatUiState]) and the
 * `approval.respond` / `ask.respond` round-trips. The pending
 * prompt itself still lives in the UI state flow; this coordinator
 * only mutates it through [state]. Transport and error formatting
 * stay in the ViewModel and are injected as callbacks.
 */
internal class AskCoordinator(
    private val state: MutableStateFlow<AgentChatUiState>,
    private val scope: CoroutineScope,
    private val sendRequest: suspend (method: String, params: JsonObject) -> JsonObject,
    private val responseError: (JsonObject) -> String,
    private val responseErrorCode: (JsonObject) -> String?,
    private val toolArgs: (callId: String) -> String,
    /** Invoked with the responded approval after the queue head advances
     *  (success / NotFound), so the VM can show the sent receipt. */
    private val onApprovalResolved: (UiApproval) -> Unit = {},
) {

    fun onApprovalRequested(event: AgentEvent.ApprovalRequested) {
        val callId = event.callId
        val eventArgs = if (event.arguments is kotlinx.serialization.json.JsonObject) {
            event.arguments.toString()
        } else {
            ""
        }
        val args = eventArgs.ifBlank { toolArgs(callId) }
        val approval = UiApproval(
            requestId = event.requestId,
            tool = event.tool,
            summary = event.summary,
            callId = callId,
            args = args,
            requestedAtMs = event.ts ?: System.currentTimeMillis(),
            alwaysPatterns = event.alwaysPatterns,
            origin = event.origin,
            tier = event.tier,
        )
        state.update { current ->
            // Engine holds up to MAX_PENDING_APPROVALS concurrently
            // (aragent-android approval.rs); enqueue in receipt order so
            // no request is overwritten, head stays in `approval`.
            val queued = AskQueues.enqueueApproval(current.pendingApprovals, approval)
            current.copy(
                pendingApprovals = queued,
                approval = queued.firstOrNull(),
                approvalSubmitting = if (queued.firstOrNull()?.requestId == approval.requestId) {
                    false
                } else {
                    current.approvalSubmitting
                },
            )
        }
    }

    /** Monotonic ask generation: incremented per newly presented ask so a
     *  late response for a superseded ask cannot resurrect it or clobber
     *  the current ask's error/submitting state (review blocker). */
    private var askGeneration = 0L

    private val respondAttempts = RespondAttemptTracker()

    /** Generation whose optimistic clear is in flight (set by [respondAsk]
     *  before clearing); the collector below must not treat that clear as
     *  an external invalidation. */
    private var optimisticClearGeneration = -1L

    /** In-flight user answer (set by [respondAsk], cleared when its
     *  response lands): lets [onToolResult] invalidate a response that
     *  is still in flight even though the ask is already cleared. */
    private var inFlightAskRequestId: String? = null
    private var inFlightAskCallId: String? = null

    init {
        // External clears (session switch/reset/disconnect/new turn in the
        // VM copies ask=null directly) must invalidate in-flight responses
        // exactly like a newer ask does — otherwise a late failure would
        // resurrect the old ask into the new state (review blocker).
        scope.launch {
            var previousAskId: String? = null
            state.collect { snapshot ->
                val currentAskId = snapshot.ask?.requestId
                if (previousAskId != null && currentAskId == null) {
                    if (askGeneration == optimisticClearGeneration) {
                        // Our own optimistic clear consumed: reset so a
                        // later external clear cannot be mistaken for it.
                        optimisticClearGeneration = -1L
                    } else {
                        askGeneration++
                    }
                }
                previousAskId = currentAskId
            }
        }
    }

    /** Synchronous invalidation for ask clears performed outside this
     *  coordinator (VM session switch/reset/disconnect/new turn copy
     *  `ask = null` directly — invisible to the collector once the ask
     *  was already optimistically cleared). Callers MUST invoke this
     *  alongside every external ask clear; an in-flight response then
     *  lands as stale and can neither resurrect the ask nor write
     *  error/submitting state. */
    fun invalidateAsk() {
        askGeneration++
        optimisticClearGeneration = -1L
        respondAttempts.clearAsks()
    }

    /** A tool finished: if the in-flight user answer belongs to this
     *  call, supersede it — a late failure must not resurrect the
     *  answered prompt (the ask is already null at this point, so
     *  the VM cannot see the match from state alone). */
    fun onToolResult(callId: String) {
        if (callId.isNotBlank() && inFlightAskCallId == callId) invalidateAsk()
    }

    private fun clearInFlightAsk(requestId: String) {
        if (inFlightAskRequestId == requestId) {
            inFlightAskRequestId = null
            inFlightAskCallId = null
        }
    }

    fun onAskRequested(event: AgentEvent.AskRequested) {
        val requestId = event.requestId
        val callId = event.callId
        val questions = event.questions.map { question ->
            UiAskQuestion(
                id = question.id,
                question = question.question,
                header = question.header.orEmpty(),
                hint = question.hint.orEmpty(),
                options = question.options.map { option ->
                    UiAskOption(
                        label = option.label,
                        description = option.description.orEmpty(),
                        preview = option.preview.orEmpty(),
                    )
                },
                multi = question.multi,
                recommended = question.recommended?.toInt(),
            )
        }
        if (questions.isNotEmpty()) {
            val incoming = UiAsk(
                requestId = requestId,
                callId = callId,
                questions = questions,
                requestedAtMs = event.ts ?: System.currentTimeMillis(),
            )
            val snapshot = state.value
            val effective = AskQueues.effectiveAsks(snapshot)
            if (effective.any { it.requestId == requestId }) return
            // Concurrent asks queue FIFO (mirrors pendingApprovals): a
            // newly arrived ask never overwrites the active one. The
            // generation only advances when the head changes so an
            // in-flight response for the active ask stays current while
            // another ask waits behind it.
            val head = snapshot.ask
            if (head == null) askGeneration++
            val queued = AskQueues.enqueueAsk(effective, incoming)
            state.update { current ->
                current.copy(
                    pendingAsks = queued,
                    ask = queued.firstOrNull(),
                    askSubmitting = if (head == null) false else current.askSubmitting,
                )
            }
        } else {
            // No parsable questions: no card can be shown, so cancel
            // immediately instead of leaving the engine waiting.
            warn("ask.requested with no parsable questions; cancelling request_id=$requestId")
            cancelAskWithoutCard(requestId)
        }
    }

    /** A malformed `ask.requested` frame failed DTO decoding. Unlike a
     *  well-formed ask with zero questions, there is no card to show;
     *  still cancel the engine gate so it never waits forever. */
    fun onMalformedAskRequested(requestId: String) {
        if (requestId.isBlank()) return
        warn("malformed ask.requested; cancelling request_id=$requestId")
        cancelAskWithoutCard(requestId)
    }

    private fun cancelAskWithoutCard(requestId: String) {
        // No card exists for this request: never touch state (a valid
        // active ask/queue must survive), only cancel this request id.
        launchAskResponse(
            requestId,
            emptyList(),
            cancelled = true,
            generation = -1L,
            sessionId = state.value.sessionId,
            captureSession = true,
            suppressOutcome = true,
        )
    }

    fun respondApproval(choice: ApprovalChoice, denyReason: String? = null) {
        val snapshot = state.value
        val approval = snapshot.approval ?: return
        if (snapshot.approvalSubmitting) return
        val sessionId = snapshot.sessionId
        val attempt = respondAttempts.beginApprovalAttempt(approval.requestId)
        state.update { it.copy(approvalSubmitting = true) }
        val params = Json.encodeToJsonElement(
            AskQueues.approvalRespondParams(approval, choice, denyReason),
        ).jsonObject
        scope.launch {
            val response = awaitFenced("approval.respond") {
                sendRequest("approval.respond", params)
            }
            if (response == null) {
                onApprovalTimeout(approval, sessionId, attempt)
                return@launch
            }
            // Stale attempt (a fence already fired or a newer attempt
            // claimed this request): never touch state, never advance the
            // FIFO queue.
            if (!respondAttempts.endApprovalAttempt(approval.requestId, attempt)) {
                warn("approval.respond stale attempt=$attempt request_id=${approval.requestId}; ignoring")
                return@launch
            }
            if (sessionId != state.value.sessionId) {
                warn("approval.respond stale session=$sessionId request_id=${approval.requestId}; ignoring")
                return@launch
            }
            val present = state.value.approval?.requestId == approval.requestId ||
                state.value.pendingApprovals.any { it.requestId == approval.requestId }
            if (!present) {
                // The gate was cleared/replaced while the reply was in
                // flight (disconnect, session switch, probe reconcile):
                // never show a receipt or error for a vanished gate.
                warn("approval.respond gate gone request_id=${approval.requestId}; ignoring")
                return@launch
            }
            val resolved = response.boolOrNull("ok") == true ||
                responseErrorCode(response) == "NotFound"
            if (resolved) {
                applyApprovalResolved(approval, sessionId, drained = true)
            } else {
                state.update {
                    it.copy(approvalSubmitting = false, error = responseError(response))
                }
            }
        }
    }

    /** Stop = deny every pending approval in the queue. */
    fun stopApprovals() {
        val snapshot = state.value
        if (snapshot.approvalSubmitting) return
        val pending = snapshot.pendingApprovals.ifEmpty { listOfNotNull(snapshot.approval) }
        if (pending.isEmpty()) return
        val sessionId = snapshot.sessionId
        val attempts = pending.associate { it.requestId to respondAttempts.beginApprovalAttempt(it.requestId) }
        state.update { it.copy(approvalSubmitting = true) }
        // Clear submitting only once every stop send settles (reply or
        // fence timeout): a new approval arriving mid-stop must not wedge
        // the card, and a sibling failure must not re-enable it while
        // sends fly.
        val inFlight = AtomicInteger(pending.size)
        for (queued in pending) {
            val attempt = attempts.getValue(queued.requestId)
            scope.launch {
                val response = awaitFenced("approval.respond") {
                    sendRequest(
                        "approval.respond",
                        Json.encodeToJsonElement(
                            ApprovalRespondParams(requestId = queued.requestId, allow = false),
                        ).jsonObject,
                    )
                }
                val drained = inFlight.decrementAndGet() == 0
                if (response == null) {
                    // Fence fired: invalidate the attempt so a late reply
                    // cannot dequeue this gate later outside the queue.
                    respondAttempts.endApprovalAttempt(queued.requestId, attempt)
                    val error = responseError(timeoutResponse("approval.respond"))
                    if (sessionId == state.value.sessionId) {
                        state.update { current ->
                            current.copy(
                                approvalSubmitting = if (drained) false else current.approvalSubmitting,
                                error = error,
                            )
                        }
                    }
                    warn("approval.respond timed out request_id=${queued.requestId}")
                    return@launch
                }
                if (!respondAttempts.endApprovalAttempt(queued.requestId, attempt)) {
                    warn("approval.respond stale attempt=$attempt request_id=${queued.requestId}; ignoring")
                    return@launch
                }
                if (response.boolOrNull("ok") == true || responseErrorCode(response) == "NotFound") {
                    applyApprovalResolved(queued, sessionId, drained)
                } else if (sessionId == state.value.sessionId) {
                    state.update { current ->
                        current.copy(
                            approvalSubmitting = if (drained) false else current.approvalSubmitting,
                            error = responseError(response),
                        )
                    }
                }
            }
        }
    }

    /** Answer the pending `ask` prompt. Optimistic clear (user QA: the
     *  card hung full-face until the engine ack roundtrip): hide at tap,
     *  restore with the error if the request actually fails. */
    fun respondAsk(answers: List<UiAskAnswer>, cancelled: Boolean) {
        val snapshot = state.value
        val ask = snapshot.ask ?: return
        if (snapshot.askSubmitting) return
        // Capture BEFORE clearing: generation + session identity decide
        // whether the async outcome may still touch state when it lands.
        val generation = askGeneration
        val sessionId = snapshot.sessionId
        val remaining = AskQueues.dequeueAsk(AskQueues.effectiveAsks(snapshot), ask.requestId)
        val nextHead = remaining.firstOrNull()
        optimisticClearGeneration = generation
        inFlightAskRequestId = ask.requestId
        inFlightAskCallId = ask.callId.takeIf { it.isNotBlank() }
        // Promoting the next queued ask supersedes the answered head's
        // outcome: bump so a late failure cannot clobber the new head.
        if (nextHead != null) askGeneration++
        state.update { it.copy(pendingAsks = remaining, ask = nextHead, askSubmitting = false) }
        launchAskResponse(ask.requestId, answers, cancelled, restoreOnError = ask, generation = generation, sessionId = sessionId, captureSession = true)
    }

    fun launchAskResponse(
        requestId: String,
        answers: List<UiAskAnswer>,
        cancelled: Boolean,
        restoreOnError: UiAsk? = null,
        generation: Long = -1L,
        sessionId: String? = null,
        captureSession: Boolean = false,
        suppressOutcome: Boolean = false,
    ) {
        val attempt = respondAttempts.beginAskAttempt(requestId)
        val params = askRespondParams(requestId, answers, cancelled)
        val context = AskResponseContext(
            requestId = requestId,
            restoreOnError = restoreOnError,
            generation = generation,
            sessionId = sessionId,
            captureSession = captureSession,
            suppressOutcome = suppressOutcome,
        )
        scope.launch {
            val response = awaitAskResponse(requestId, params)
            // Attempt fence: a reply landing after a newer attempt claimed
            // this request (or after a fence invalidated it) is stale and
            // must never touch state.
            if (!respondAttempts.endAskAttempt(requestId, attempt)) {
                warn("ask.respond stale attempt=$attempt request_id=$requestId; ignoring")
            } else {
                applyAskResponse(context, response)
            }
        }
    }

    private fun askRespondParams(
        requestId: String,
        answers: List<UiAskAnswer>,
        cancelled: Boolean,
    ): JsonObject = Json.encodeToJsonElement(
        AskRespondParams(
            requestId = requestId,
            answers = answers.map { answer ->
                AskAnswer(
                    id = answer.id,
                    selectedOptions = answer.selectedOptions,
                    customInput = answer.customInput.trim().takeIf { it.isNotEmpty() },
                )
            },
            cancelled = cancelled,
        ),
    ).jsonObject

    private suspend fun awaitAskResponse(requestId: String, params: JsonObject): JsonObject? =
        try {
            awaitFenced("ask.respond") { sendRequest("ask.respond", params) }
        } finally {
            // Every exit (normal, stale, suppressed, timed out,
            // cancellation, throwing sendRequest): never leak the
            // in-flight marker into later asks (review nit).
            clearInFlightAsk(requestId)
        }

    private fun applyAskResponse(context: AskResponseContext, response: JsonObject?) {
        if (response == null) {
            onAskTimeout(context)
            return
        }
        // Stale-response guard: a newer ask, an external clear, or a
        // session switch superseded this ask while the request was in
        // flight — its outcome must not touch current state (no
        // resurrection, no error clobber of the current ask).
        val current = (context.generation < 0L || context.generation == askGeneration) &&
            (!context.captureSession || context.sessionId == state.value.sessionId)
        when {
            !current -> warn(
                "ask.respond stale generation=${context.generation} session=${context.sessionId}" +
                    " request_id=${context.requestId}; ignoring",
            )
            // Malformed auto-cancel arrived while a valid ask was
            // pending: its outcome must not touch state at all
            // (the cancel request itself was already sent).
            context.suppressOutcome -> warn(
                "ask.respond malformed outcome suppressed request_id=${context.requestId}",
            )
            response.boolOrNull("ok") == true || responseErrorCode(response) == "NotFound" ->
                applyAskResolved(context.requestId)
            else -> applyAskFailure(response, context.restoreOnError)
        }
    }

    private fun applyAskResolved(requestId: String) {
        state.update { state ->
            val remaining = AskQueues.dequeueAsk(AskQueues.effectiveAsks(state), requestId)
            if (state.ask?.requestId == requestId) {
                state.copy(
                    pendingAsks = remaining,
                    ask = remaining.firstOrNull(),
                    askSubmitting = false,
                )
            } else {
                // Never clobber a different active ask; only
                // drop this request id if it was queued.
                state.copy(pendingAsks = remaining)
            }
        }
    }

    private fun applyAskFailure(response: JsonObject, restoreOnError: UiAsk?) {
        state.update {
            when {
                restoreOnError != null && it.ask == null -> it.copy(
                    pendingAsks = AskQueues.enqueueAsk(AskQueues.effectiveAsks(it), restoreOnError),
                    ask = restoreOnError,
                    askSubmitting = false,
                    error = responseError(response),
                )
                // A valid ask owns the state: never overwrite
                // its error/submitting state with ours.
                it.ask != null -> it
                else -> it.copy(askSubmitting = false, error = responseError(response))
            }
        }
    }

    /** Sends [request] on a child coroutine and awaits it at most
     *  [RESPOND_TIMEOUT_MS]. The runtime's `request` is a blocking Binder
     *  call, so the child is deliberately detached from the wait: on
     *  timeout this returns `null` and the late reply is left unread, and
     *  the caller invalidates the attempt token so it can never touch
     *  state or advance the FIFO queue. */
    private suspend fun awaitFenced(
        method: String,
        request: suspend () -> JsonObject,
    ): JsonObject? {
        val pending = scope.async {
            runCatching { request() }.getOrElse { failure ->
                when (failure) {
                    is CancellationException -> throw failure
                    is Exception -> failedResponse(method, failure.message ?: failure.javaClass.simpleName)
                    else -> throw failure
                }
            }
        }
        return withTimeoutOrNull(RESPOND_TIMEOUT_MS) { pending.await() }
    }

    private fun applyApprovalResolved(approval: UiApproval, sessionId: String?, drained: Boolean) {
        val before = AskQueues.effectiveApprovals(state.value)
        val updated = state.updateAndGet { current ->
            approvalStateAfterResolved(current, approval, sessionId, drained)
        }
        // Derived from committed before/after states (no external
        // mutation inside the CAS transform, which may retry).
        val advanced = before.any { it.requestId == approval.requestId } &&
            AskQueues.effectiveApprovals(updated).none { it.requestId == approval.requestId }
        if (advanced) onApprovalResolved(approval)
    }

    /** Fence timeout for a single approval reply: clear submitting +
     *  surface the error, keep the gate queued (never optimistically
     *  advance the FIFO queue on a lost reply), then ask `session.status`
     *  whether the gate is actually gone. */
    private fun onApprovalTimeout(approval: UiApproval, sessionId: String?, attempt: Long) {
        if (!respondAttempts.endApprovalAttempt(approval.requestId, attempt)) return
        val current = state.value
        if (sessionId != current.sessionId) {
            warn("approval.respond timeout stale session=$sessionId request_id=${approval.requestId}")
            return
        }
        val present = current.approval?.requestId == approval.requestId ||
            current.pendingApprovals.any { it.requestId == approval.requestId }
        if (present) {
            val timeoutError = responseError(timeoutResponse("approval.respond"))
            if (current.approval?.requestId == approval.requestId) {
                state.update { it.copy(approvalSubmitting = false, error = timeoutError) }
            }
            warn("approval.respond timed out request_id=${approval.requestId}; queue kept until probe")
            reconcileTimedOutApproval(approval, sessionId, timeoutError)
        }
    }

    /** Timed-out approval reconciliation via a non-destructive
     *  `session.status` probe: only an answered probe that no longer lists
     *  the request id advances the FIFO queue (receipt fires then). */
    private fun reconcileTimedOutApproval(approval: UiApproval, sessionId: String?, timeoutError: String) {
        scope.launch {
            val status = probeSessionStatus(sessionId, sendRequest) ?: return@launch
            if (!status.active || !status.matched) return@launch
            if (sessionId != state.value.sessionId) return@launch
            state.update { current ->
                if (current.sessionId == sessionId) withHookWarningsFromStatus(current, status) else current
            }
            if (status.pendingGates.any { it.requestId == approval.requestId }) return@launch
            val before = state.value
            val updated = state.updateAndGet { current ->
                approvalStateAfterTimeoutReconcile(current, approval.requestId, timeoutError)
            }
            val advanced = AskQueues.effectiveApprovals(before)
                .any { it.requestId == approval.requestId } &&
                AskQueues.effectiveApprovals(updated).none { it.requestId == approval.requestId }
            val advancedHead = advanced && before.approval?.requestId == approval.requestId
            if (advanced) {
                warn("approval.respond timeout reconciled request_id=${approval.requestId}")
                if (advancedHead) onApprovalResolved(approval)
            }
        }
    }

    /** Fence timeout for an ask reply: the optimistic clear is superseded —
     *  restore the gate (deduped, queued behind any active ask), surface
     *  the error, and reconcile via `session.status`. A late outcome can
     *  no longer land (the generation advances). */
    private fun onAskTimeout(context: AskResponseContext) {
        val requestId = context.requestId
        if (context.suppressOutcome || context.generation < 0L) {
            warn("ask.respond timeout ignored request_id=$requestId")
            return
        }
        val current = context.generation == askGeneration &&
            (!context.captureSession || context.sessionId == state.value.sessionId)
        if (!current) {
            warn(
                "ask.respond timeout stale generation=${context.generation}" +
                    " session=${context.sessionId} request_id=$requestId; ignoring",
            )
            return
        }
        val timeoutError = responseError(timeoutResponse("ask.respond"))
        val restore = context.restoreOnError
        var restored = false
        if (restore != null && state.value.ask == null) {
            askGeneration++
            restored = true
            state.update { state ->
                state.copy(
                    pendingAsks = AskQueues.enqueueAsk(AskQueues.effectiveAsks(state), restore),
                    ask = restore,
                    askSubmitting = false,
                    error = timeoutError,
                )
            }
        } else if (state.value.ask == null) {
            state.update { it.copy(askSubmitting = false, error = timeoutError) }
        }
        warn("ask.respond timed out request_id=$requestId restored=$restored")
        if (restored && restore != null) {
            reconcileTimedOutAsk(restore, context.sessionId, timeoutError)
        }
    }

    /** Timed-out ask reconciliation via `session.status`: only an answered
     *  probe that no longer lists the request id drops the restored gate. */
    private fun reconcileTimedOutAsk(restored: UiAsk, sessionId: String?, timeoutError: String) {
        scope.launch {
            val status = probeSessionStatus(sessionId, sendRequest) ?: return@launch
            if (!status.active || !status.matched) return@launch
            if (sessionId != state.value.sessionId) return@launch
            state.update { current ->
                if (current.sessionId == sessionId) withHookWarningsFromStatus(current, status) else current
            }
            if (status.pendingGates.any { it.requestId == restored.requestId }) return@launch
            val before = state.value
            val updated = state.updateAndGet { current ->
                askStateAfterTimeoutReconcile(current, restored.requestId, timeoutError)
            }
            val advanced = AskQueues.effectiveAsks(before)
                .any { it.requestId == restored.requestId } &&
                AskQueues.effectiveAsks(updated).none { it.requestId == restored.requestId }
            // Generation bump stays outside the CAS transform (pure
            // state transition); it runs synchronously right after
            // the committed update on this scope, so no in-flight
            // response can interleave.
            if (advanced && before.ask?.requestId == restored.requestId) askGeneration++
            if (advanced) warn("ask.respond timeout reconciled request_id=${restored.requestId}")
        }
    }

    /** Foreground gate recovery: backgrounding clears the local
     *  gates, so on return probe `session.status` and restore any
     *  gate the engine still holds (or resync when the turn ended
     *  meanwhile). Unknown probe result leaves state untouched.
     *
     *  [wasRunningAtBackground] is the VM's snapshot of `running` taken
     *  when the app backgrounded (background polls do not drain, so a
     *  turn that finished in the background still reads `running`
     *  locally): the decision must resync for it instead of trusting
     *  a stale local stream. [localSynced] is the VM's proof that no
     *  events were known-missed while backgrounded (no pending
     *  bridge-overflow mark); the idle+synced skip additionally
     *  requires no local running turn and no local gates here. */
    suspend fun recoverGatesOnForeground(
        wasRunningAtBackground: Boolean = false,
        localSynced: Boolean = true,
        resync: suspend () -> Unit,
    ) {
        val snapshot = state.value
        val sessionId = snapshot.sessionId ?: return
        val localIdleSynced = localSynced &&
            !snapshot.running &&
            snapshot.ask == null &&
            snapshot.pendingAsks.isEmpty() &&
            snapshot.approval == null &&
            snapshot.pendingApprovals.isEmpty()
        val status = probeSessionStatus(sessionId, sendRequest) ?: return
        reconcileFromStatus(
            sessionId = sessionId,
            status = status,
            wasRunningAtBackground = wasRunningAtBackground,
            localIdleSynced = localIdleSynced,
            resync = resync,
        )
    }

    /** Reconcile pending gates from an already-probed `session.status`
     *  ([pendingGateProbeDecision] is the shared decision tree):
     *  - unknown/mismatched/inactive status: no-op;
     *  - `running == false`: the turn ended while we were not listening —
     *    invoke [resync] (full snapshot resync);
     *  - `pending_gates` non-empty: restore every gate missing locally,
     *    deduped by `request_id`, in engine `request_id` order (approvals
     *    into the approval queue, asks queued behind the active ask);
     *  - `running == true` with empty `pending_gates`: the turn is still
     *    live — never reset the active stream to idle, touch nothing. */
    suspend fun reconcileFromStatus(
        sessionId: String,
        status: SessionStatusResult,
        wasRunningAtBackground: Boolean = false,
        localIdleSynced: Boolean = false,
        resync: suspend () -> Unit,
    ) {
        if (sessionId != state.value.sessionId) return
        // Every applied status refreshes the hook-warning surface
        // (active/matched guard inside the helper).
        state.update { current ->
            if (current.sessionId == sessionId) withHookWarningsFromStatus(current, status) else current
        }
        when (pendingGateProbeDecision(status, wasRunningAtBackground, localIdleSynced)) {
            PendingGateProbeDecision.IGNORE,
            PendingGateProbeDecision.KEEP_LIVE_TURN,
            PendingGateProbeDecision.SKIP_IDLE_SYNCED,
            -> return
            PendingGateProbeDecision.RESYNC -> resync()
            PendingGateProbeDecision.RESTORE_GATES -> restoreMissingGates(
                state = state,
                sessionId = sessionId,
                status = status,
                toolArgs = toolArgs,
                warn = ::warn,
            )
        }
    }

    private fun warn(message: String) {
        DiagLog.w("ask", "ask_warning", message)
    }
}

/** Queue helpers shared by the coordinator, the view model, and tests. */
internal object AskQueues {
    /** Pending approvals in receipt order; `AgentChatUiState.approval` is the head. */
    fun effectiveApprovals(state: AgentChatUiState): List<UiApproval> =
        state.pendingApprovals.ifEmpty { listOfNotNull(state.approval) }

    /** Map a card choice to `approval.respond` params (back-compat `allow`). */
    fun approvalRespondParams(
        approval: UiApproval,
        choice: ApprovalChoice,
        denyReason: String?,
    ): ApprovalRespondParams =
        ApprovalRespondParams(
            requestId = approval.requestId,
            allow = choice != ApprovalChoice.DENY,
            alwaysPatterns = if (choice == ApprovalChoice.ALLOW_ALWAYS) {
                approval.alwaysPatterns
            } else {
                emptyList()
            },
            denyReason = if (choice == ApprovalChoice.DENY) {
                denyReason?.trim()?.takeIf { it.isNotEmpty() }
            } else {
                null
            },
        )

    /** Append [approval] unless its requestId is already queued (receipt order). */
    fun enqueueApproval(queue: List<UiApproval>, approval: UiApproval): List<UiApproval> =
        if (queue.any { it.requestId == approval.requestId }) queue else queue + approval

    /** Drop the entry for [requestId]; unknown ids leave the queue unchanged. */
    fun dequeueApproval(queue: List<UiApproval>, requestId: String): List<UiApproval> =
        queue.filterNot { it.requestId == requestId }

    /** Drop entries bound to [callId] (e.g. resolved by a tool result); blank callId is a no-op. */
    fun removeApprovalsForCall(queue: List<UiApproval>, callId: String): List<UiApproval> =
        if (callId.isBlank()) queue else queue.filterNot { it.callId == callId }

    /** Pending asks in receipt order; [AgentChatUiState.ask] is the head. */
    fun effectiveAsks(state: AgentChatUiState): List<UiAsk> =
        state.pendingAsks.ifEmpty { listOfNotNull(state.ask) }

    /** Append [ask] unless its requestId is already queued (receipt order). */
    fun enqueueAsk(queue: List<UiAsk>, ask: UiAsk): List<UiAsk> =
        if (queue.any { it.requestId == ask.requestId }) queue else queue + ask

    /** Drop the ask entry for [requestId]; unknown ids leave the queue unchanged. */
    fun dequeueAsk(queue: List<UiAsk>, requestId: String): List<UiAsk> =
        queue.filterNot { it.requestId == requestId }

    /** Drop asks bound to [callId] (e.g. resolved by a tool result); blank callId is a no-op. */
    fun removeAsksForCall(queue: List<UiAsk>, callId: String): List<UiAsk> =
        if (callId.isBlank()) queue else queue.filterNot { it.callId == callId }
}

/** Pure approval-queue advance after an acknowledged resolve:
 *  session-guarded, unknown ids leave state untouched. */
internal fun approvalStateAfterResolved(
    state: AgentChatUiState,
    approval: UiApproval,
    sessionId: String?,
    drained: Boolean,
): AgentChatUiState {
    if (sessionId != state.sessionId) return state
    val effective = AskQueues.effectiveApprovals(state)
    if (effective.none { it.requestId == approval.requestId }) return state
    val queued = AskQueues.dequeueApproval(effective, approval.requestId)
    return state.copy(
        pendingApprovals = queued,
        approval = queued.firstOrNull(),
        approvalSubmitting = if (drained) false else state.approvalSubmitting,
    )
}

/** Pure approval-queue drop after a timeout probe proves the gate
 *  gone: head removal clears submitting/timeout error, a queued
 *  (non-head) removal leaves the active head untouched. */
internal fun approvalStateAfterTimeoutReconcile(
    state: AgentChatUiState,
    requestId: String,
    timeoutError: String,
): AgentChatUiState {
    val effective = AskQueues.effectiveApprovals(state)
    if (effective.none { it.requestId == requestId }) return state
    return if (state.approval?.requestId == requestId) {
        val queued = AskQueues.dequeueApproval(effective, requestId)
        state.copy(
            pendingApprovals = queued,
            approval = queued.firstOrNull(),
            approvalSubmitting = false,
            error = if (state.error == timeoutError) null else state.error,
        )
    } else {
        state.copy(pendingApprovals = AskQueues.dequeueApproval(effective, requestId))
    }
}

/** Pure ask-queue drop after a timeout probe proves the gate gone
 *  (ask analogue of [approvalStateAfterTimeoutReconcile]). */
internal fun askStateAfterTimeoutReconcile(
    state: AgentChatUiState,
    requestId: String,
    timeoutError: String,
): AgentChatUiState {
    val effective = AskQueues.effectiveAsks(state)
    if (effective.none { it.requestId == requestId }) return state
    return if (state.ask?.requestId == requestId) {
        val remaining = AskQueues.dequeueAsk(effective, requestId)
        state.copy(
            pendingAsks = remaining,
            ask = remaining.firstOrNull(),
            askSubmitting = false,
            error = if (state.error == timeoutError) null else state.error,
        )
    } else {
        state.copy(pendingAsks = AskQueues.dequeueAsk(effective, requestId))
    }
}

/** Pure merge of probe-restored gates into the pending queues,
 *  deduped by `request_id` against the committed state. */
internal fun stateAfterRestoringMissingGates(
    state: AgentChatUiState,
    missingApprovals: List<UiApproval>,
    missingAsks: List<UiAsk>,
): AgentChatUiState {
    var next = state
    if (missingApprovals.isNotEmpty()) {
        val existing = AskQueues.effectiveApprovals(next)
        val fresh = missingApprovals.filter { gate ->
            existing.none { it.requestId == gate.requestId }
        }
        if (fresh.isNotEmpty()) {
            val merged = existing + fresh
            next = next.copy(
                pendingApprovals = merged,
                approval = merged.firstOrNull(),
                approvalSubmitting = if (next.approval == null) false else next.approvalSubmitting,
            )
        }
    }
    if (missingAsks.isNotEmpty()) {
        val existing = AskQueues.effectiveAsks(next)
        val fresh = missingAsks.filter { gate ->
            existing.none { it.requestId == gate.requestId }
        }
        if (fresh.isNotEmpty()) {
            val head = next.ask
            val merged = existing + fresh
            next = next.copy(
                pendingAsks = merged,
                ask = merged.firstOrNull(),
                askSubmitting = if (head == null) false else next.askSubmitting,
            )
        }
    }
    return next
}

/** Reconcile pending gates from an already-probed `session.status`. */
internal fun restoreMissingGates(
    state: MutableStateFlow<AgentChatUiState>,
    sessionId: String,
    status: SessionStatusResult,
    toolArgs: (callId: String) -> String,
    warn: (String) -> Unit,
) {
    val missingApprovals = status.pendingGates
        .mapNotNull { gate -> if (gate.kind == "approval") restoredApproval(gate, toolArgs) else null }
        .distinctBy { it.requestId }
    val missingAsks = status.pendingGates
        .mapNotNull { gate -> if (gate.kind == "ask") restoredAsk(gate) else null }
        .distinctBy { it.requestId }
    val before = state.value
    val updated = state.updateAndGet { current ->
        withHookWarningsFromStatus(
            stateAfterRestoringMissingGates(current, missingApprovals, missingAsks),
            status,
        )
    }
    val added = (AskQueues.effectiveApprovals(updated).size - AskQueues.effectiveApprovals(before).size) +
        (AskQueues.effectiveAsks(updated).size - AskQueues.effectiveAsks(before).size)
    if (added > 0) {
        warn("session.status restored $added missing gate(s) session=$sessionId")
    }
}

/** Rebuild a missing approval gate from `session.status.pending_gates`. */
internal fun restoredApproval(
    gate: PendingGateView,
    toolArgs: (callId: String) -> String,
): UiApproval? {
    val prompt = gate.approval ?: return null
    val args = (prompt.arguments as? JsonObject)?.toString().orEmpty().ifBlank {
        toolArgs(prompt.callId)
    }
    return UiApproval(
        requestId = gate.requestId,
        tool = prompt.tool,
        summary = prompt.summary,
        callId = prompt.callId,
        args = args,
        // Probe-restored gates carry no engine timestamp (0 = unknown,
        // hides the waiting-age tag) so stale ages are never invented.
        requestedAtMs = 0L,
        alwaysPatterns = prompt.alwaysPatterns,
        origin = prompt.origin,
        tier = prompt.tier,
    )
}

/** Rebuild a missing ask gate from `session.status.pending_gates`. */
internal fun restoredAsk(gate: PendingGateView): UiAsk? {
    val prompt = gate.ask ?: return null
    val questions = prompt.questions.map { question ->
        UiAskQuestion(
            id = question.id,
            question = question.question,
            header = question.header.orEmpty(),
            hint = question.hint.orEmpty(),
            options = question.options.map { option ->
                UiAskOption(
                    label = option.label,
                    description = option.description.orEmpty(),
                    preview = option.preview.orEmpty(),
                )
            },
            multi = question.multi,
            recommended = question.recommended?.toInt(),
        )
    }
    return if (questions.isEmpty()) {
        null
    } else {
        UiAsk(
            requestId = gate.requestId,
            callId = prompt.callId,
            questions = questions,
            requestedAtMs = 0L,
        )
    }
}

/** Decision for a non-destructive `session.status` probe used by the
 *  pending-gate / pending-overflow reconciliation. */
internal enum class PendingGateProbeDecision {
    /** No active/matched actor (or missing result): know nothing, touch nothing. */
    IGNORE,

    /** `running == false`: the turn ended while we were not listening — resync. */
    RESYNC,

    /** `running == true` with outstanding gates: restore the missing ones. */
    RESTORE_GATES,

    /** `running == true` with no gates: the turn is live; never reset the stream. */
    KEEP_LIVE_TURN,

    /** Engine idle and local state proven idle+synced (no local
     *  running turn/gates, no known-missed events): foreground
     *  recovery may skip the resync; the resumed poll still drains
     *  any queued backlog events. */
    SKIP_IDLE_SYNCED,
}

internal fun pendingGateProbeDecision(result: SessionStatusResult?): PendingGateProbeDecision =
    pendingGateProbeDecision(
        result = result,
        wasRunningAtBackground = false,
        localIdleSynced = false,
    )

/** Foreground-aware probe decision: a turn that was running when
 *  the app backgrounded and has finished in the background
 *  ([wasRunningAtBackground] with `running == false`) must resync —
 *  the local stream stopped draining, so its timeline/watermark
 *  cannot be trusted. The resync is skipped only when local state
 *  is proven idle+synced ([localIdleSynced]); every other idle
 *  engine result resyncs. The one-arg overload keeps the legacy
 *  overflow-probe mapping (idle always resyncs). */
internal fun pendingGateProbeDecision(
    result: SessionStatusResult?,
    wasRunningAtBackground: Boolean,
    localIdleSynced: Boolean,
): PendingGateProbeDecision = when {
    result?.active != true || result.matched != true -> PendingGateProbeDecision.IGNORE
    !result.running -> if (!wasRunningAtBackground && localIdleSynced) {
        PendingGateProbeDecision.SKIP_IDLE_SYNCED
    } else {
        PendingGateProbeDecision.RESYNC
    }
    result.pendingGates.isNotEmpty() -> PendingGateProbeDecision.RESTORE_GATES
    else -> PendingGateProbeDecision.KEEP_LIVE_TURN
}

/**
 * Whether one question counts as answered for submit enablement.
 * Free-text questions (no options) need non-blank text; option questions
 * need a ready selection, or non-blank custom text when the custom
 * option is selected (an empty selected custom blocks submit).
 */
internal fun isAskQuestionAnswered(
    question: UiAskQuestion,
    selectedOptions: List<String>,
    customSelected: Boolean,
    customText: String,
): Boolean =
    if (question.options.isEmpty() || customSelected) {
        customText.isNotBlank()
    } else {
        selectedOptions.isNotEmpty()
    }

/**
 * Build the submitted answer for one question: ready labels stay in
 * `selectedOptions`, the custom text rides `customInput` (wire
 * `custom_input`, see ProtocolDtos.AskAnswer). Single-select with the
 * custom option selected drops ready labels (radio semantics); an
 * unselected custom contributes no text; free-text questions always
 * carry their text.
 */
internal fun buildUiAskAnswer(
    question: UiAskQuestion,
    selectedOptions: List<String>,
    customSelected: Boolean,
    customText: String,
): UiAskAnswer =
    UiAskAnswer(
        id = question.id,
        selectedOptions = if (customSelected && !question.multi) emptyList() else selectedOptions,
        customInput = if (question.options.isNotEmpty() && !customSelected) "" else customText.trim(),
    )
