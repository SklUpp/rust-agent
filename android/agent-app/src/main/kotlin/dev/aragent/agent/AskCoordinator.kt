package dev.aragent.agent

import dev.aragent.core.diagnostics.DiagLog
import dev.aragent.core.json.boolOrNull
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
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
            val queued = enqueueApproval(current.pendingApprovals, approval)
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

    /** Monotonic respond attempt token: each launch claims a fresh token
     *  and only a current token may touch state. A timed-out attempt is
     *  invalidated, so a late reply from a still-blocked Binder thread is
     *  ignored (never dequeues/advances the FIFO queue, never clobbers a
     *  newer attempt or ask). */
    private var respondAttemptSeq = 0L
    private val approvalAttempts = mutableMapOf<String, Long>()
    private val askAttempts = mutableMapOf<String, Long>()

    private fun beginApprovalAttempt(requestId: String): Long {
        val token = ++respondAttemptSeq
        approvalAttempts[requestId] = token
        return token
    }

    private fun endApprovalAttempt(requestId: String, token: Long): Boolean {
        if (approvalAttempts[requestId] != token) return false
        approvalAttempts.remove(requestId)
        return true
    }

    private fun beginAskAttempt(requestId: String): Long {
        val token = ++respondAttemptSeq
        askAttempts[requestId] = token
        return token
    }

    private fun endAskAttempt(requestId: String, token: Long): Boolean {
        if (askAttempts[requestId] != token) return false
        askAttempts.remove(requestId)
        return true
    }

    /** Synthetic error payload for a failed/timeout respond round-trip, so
     *  the existing [responseError] formatter and its diagnostics logging
     *  stay the single error surface. */
    private fun failureResponse(method: String, code: String, message: String): JsonObject =
        buildJsonObject {
            put("ok", false)
            putJsonObject("error") {
                put("code", code)
                put("message", message)
            }
        }

    private fun timeoutResponse(method: String): JsonObject =
        failureResponse(method, "Timeout", "$method timed out after ${RESPOND_TIMEOUT_MS / 1000}s")

    private fun failedResponse(method: String, failure: Exception): JsonObject =
        failureResponse(
            method,
            "Internal",
            "$method failed: ${failure.message ?: failure.javaClass.simpleName}",
        )

    /** Bounded non-destructive `session.status` probe used to reconcile a
     *  timed-out respond or restore missed gates. `null` means unknown
     *  (timeout, error, or malformed reply) — callers must leave state
     *  untouched. */
    private suspend fun probeSessionStatus(sessionId: String?): SessionStatusResult? {
        if (sessionId.isNullOrBlank()) return null
        val response = withTimeoutOrNull(RESPOND_STATUS_PROBE_TIMEOUT_MS) {
            sendRequest("session.status", buildJsonObject { put("session_id", sessionId) })
        } ?: return null
        if (response.boolOrNull("ok") != true) return null
        return response.resultOrNull<SessionStatusResult>()
    }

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
        askAttempts.clear()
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
            val effective = effectiveAsks(snapshot)
            if (effective.any { it.requestId == requestId }) return
            // Concurrent asks queue FIFO (mirrors pendingApprovals): a
            // newly arrived ask never overwrites the active one. The
            // generation only advances when the head changes so an
            // in-flight response for the active ask stays current while
            // another ask waits behind it.
            val head = snapshot.ask
            if (head == null) askGeneration++
            val queued = enqueueAsk(effective, incoming)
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
        val attempt = beginApprovalAttempt(approval.requestId)
        state.update { it.copy(approvalSubmitting = true) }
        val params = Json.encodeToJsonElement(
            approvalRespondParams(approval, choice, denyReason),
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
            if (!endApprovalAttempt(approval.requestId, attempt)) {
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
        val attempts = pending.associate { it.requestId to beginApprovalAttempt(it.requestId) }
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
                    endApprovalAttempt(queued.requestId, attempt)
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
                if (!endApprovalAttempt(queued.requestId, attempt)) {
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
        val remaining = dequeueAsk(effectiveAsks(snapshot), ask.requestId)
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
        val attempt = beginAskAttempt(requestId)
        val params = Json.encodeToJsonElement(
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
        scope.launch {
            val response = try {
                awaitFenced("ask.respond") { sendRequest("ask.respond", params) }
            } finally {
                // Every exit (normal, stale, suppressed, timed out,
                // cancellation, throwing sendRequest): never leak the
                // in-flight marker into later asks (review nit).
                clearInFlightAsk(requestId)
            }
            // Attempt fence: a reply landing after a newer attempt claimed
            // this request (or after a fence invalidated it) is stale and
            // must never touch state.
            if (!endAskAttempt(requestId, attempt)) {
                warn("ask.respond stale attempt=$attempt request_id=$requestId; ignoring")
                return@launch
            }
            if (response == null) {
                onAskTimeout(requestId, generation, sessionId, captureSession, restoreOnError, suppressOutcome)
                return@launch
            }
            val ok = response.boolOrNull("ok") == true
            // Stale-response guard: a newer ask, an external clear, or a
            // session switch superseded this ask while the request was in
            // flight — its outcome must not touch current state (no
            // resurrection, no error clobber of the current ask).
            val current = (generation < 0L || generation == askGeneration) &&
                (!captureSession || sessionId == state.value.sessionId)
            if (!current) {
                warn("ask.respond stale generation=$generation session=$sessionId request_id=$requestId; ignoring")
                return@launch
            }
            if (suppressOutcome) {
                // Malformed auto-cancel arrived while a valid ask was
                // pending: its outcome must not touch state at all
                // (the cancel request itself was already sent).
                warn("ask.respond malformed outcome suppressed request_id=$requestId")
                return@launch
            }
            if (ok || responseErrorCode(response) == "NotFound") {
                state.update { state ->
                    val remaining = dequeueAsk(effectiveAsks(state), requestId)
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
            } else {
                state.update {
                    when {
                        restoreOnError != null && it.ask == null -> it.copy(
                            pendingAsks = enqueueAsk(effectiveAsks(it), restoreOnError),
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
            try {
                request()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                failedResponse(method, failure)
            }
        }
        return withTimeoutOrNull(RESPOND_TIMEOUT_MS) { pending.await() }
    }

    private fun applyApprovalResolved(approval: UiApproval, sessionId: String?, drained: Boolean) {
        var advanced = false
        state.update { current ->
            if (sessionId != current.sessionId) return@update current
            val effective = effectiveApprovals(current)
            if (effective.none { it.requestId == approval.requestId }) return@update current
            val queued = dequeueApproval(effective, approval.requestId)
            advanced = true
            current.copy(
                pendingApprovals = queued,
                approval = queued.firstOrNull(),
                approvalSubmitting = if (drained) false else current.approvalSubmitting,
            )
        }
        if (advanced) onApprovalResolved(approval)
    }

    /** Fence timeout for a single approval reply: clear submitting +
     *  surface the error, keep the gate queued (never optimistically
     *  advance the FIFO queue on a lost reply), then ask `session.status`
     *  whether the gate is actually gone. */
    private fun onApprovalTimeout(approval: UiApproval, sessionId: String?, attempt: Long) {
        if (!endApprovalAttempt(approval.requestId, attempt)) return
        if (sessionId != state.value.sessionId) {
            warn("approval.respond timeout stale session=$sessionId request_id=${approval.requestId}")
            return
        }
        val current = state.value
        val present = current.approval?.requestId == approval.requestId ||
            current.pendingApprovals.any { it.requestId == approval.requestId }
        if (!present) return
        val timeoutError = responseError(timeoutResponse("approval.respond"))
        if (current.approval?.requestId == approval.requestId) {
            state.update { it.copy(approvalSubmitting = false, error = timeoutError) }
        }
        warn("approval.respond timed out request_id=${approval.requestId}; queue kept until probe")
        reconcileTimedOutApproval(approval, sessionId, timeoutError)
    }

    /** Timed-out approval reconciliation via a non-destructive
     *  `session.status` probe: only an answered probe that no longer lists
     *  the request id advances the FIFO queue (receipt fires then). */
    private fun reconcileTimedOutApproval(approval: UiApproval, sessionId: String?, timeoutError: String) {
        scope.launch {
            val status = probeSessionStatus(sessionId) ?: return@launch
            if (!status.active || !status.matched) return@launch
            if (sessionId != state.value.sessionId) return@launch
            if (status.pendingGates.any { it.requestId == approval.requestId }) return@launch
            var advanced = false
            var advancedHead = false
            state.update { current ->
                val effective = effectiveApprovals(current)
                if (effective.none { it.requestId == approval.requestId }) return@update current
                advanced = true
                if (current.approval?.requestId == approval.requestId) {
                    advancedHead = true
                    val queued = dequeueApproval(effective, approval.requestId)
                    current.copy(
                        pendingApprovals = queued,
                        approval = queued.firstOrNull(),
                        approvalSubmitting = false,
                        error = if (current.error == timeoutError) null else current.error,
                    )
                } else {
                    // A queued (non-head) gate: drop it from the queue; the
                    // active head and its submitting state stay untouched.
                    current.copy(pendingApprovals = dequeueApproval(effective, approval.requestId))
                }
            }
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
    private fun onAskTimeout(
        requestId: String,
        generation: Long,
        sessionId: String?,
        captureSession: Boolean,
        restoreOnError: UiAsk?,
        suppressOutcome: Boolean,
    ) {
        if (suppressOutcome || generation < 0L) {
            warn("ask.respond timeout ignored request_id=$requestId")
            return
        }
        val current = generation == askGeneration &&
            (!captureSession || sessionId == state.value.sessionId)
        if (!current) {
            warn("ask.respond timeout stale generation=$generation session=$sessionId request_id=$requestId; ignoring")
            return
        }
        val timeoutError = responseError(timeoutResponse("ask.respond"))
        val restore = restoreOnError
        var restored = false
        if (restore != null && state.value.ask == null) {
            askGeneration++
            restored = true
            state.update { state ->
                state.copy(
                    pendingAsks = enqueueAsk(effectiveAsks(state), restore),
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
            reconcileTimedOutAsk(restore, sessionId, timeoutError)
        }
    }

    /** Timed-out ask reconciliation via `session.status`: only an answered
     *  probe that no longer lists the request id drops the restored gate. */
    private fun reconcileTimedOutAsk(restored: UiAsk, sessionId: String?, timeoutError: String) {
        scope.launch {
            val status = probeSessionStatus(sessionId) ?: return@launch
            if (!status.active || !status.matched) return@launch
            if (sessionId != state.value.sessionId) return@launch
            if (status.pendingGates.any { it.requestId == restored.requestId }) return@launch
            var advanced = false
            state.update { current ->
                val effective = effectiveAsks(current)
                if (effective.none { it.requestId == restored.requestId }) return@update current
                advanced = true
                if (current.ask?.requestId == restored.requestId) {
                    askGeneration++
                    val remaining = dequeueAsk(effective, restored.requestId)
                    current.copy(
                        pendingAsks = remaining,
                        ask = remaining.firstOrNull(),
                        askSubmitting = false,
                        error = if (current.error == timeoutError) null else current.error,
                    )
                } else {
                    current.copy(pendingAsks = dequeueAsk(effective, restored.requestId))
                }
            }
            if (advanced) warn("ask.respond timeout reconciled request_id=${restored.requestId}")
        }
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
        resync: suspend () -> Unit,
    ) {
        if (sessionId != state.value.sessionId) return
        when (pendingGateProbeDecision(status)) {
            PendingGateProbeDecision.IGNORE,
            PendingGateProbeDecision.KEEP_LIVE_TURN,
            -> return
            PendingGateProbeDecision.RESYNC -> resync()
            PendingGateProbeDecision.RESTORE_GATES -> restoreMissingGates(sessionId, status)
        }
    }

    private fun restoreMissingGates(sessionId: String, status: SessionStatusResult) {
        val missingApprovals = status.pendingGates
            .mapNotNull { gate -> if (gate.kind == "approval") restoredApproval(gate) else null }
            .distinctBy { it.requestId }
        val missingAsks = status.pendingGates
            .mapNotNull { gate -> if (gate.kind == "ask") restoredAsk(gate) else null }
            .distinctBy { it.requestId }
        var added = 0
        state.update { current ->
            var next = current
            if (missingApprovals.isNotEmpty()) {
                val existing = effectiveApprovals(next)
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
                    added += fresh.size
                }
            }
            if (missingAsks.isNotEmpty()) {
                val existing = effectiveAsks(next)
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
                    added += fresh.size
                }
            }
            next
        }
        if (added > 0) {
            warn("session.status restored $added missing gate(s) session=$sessionId")
        }
    }

    /** Rebuild a missing approval gate from `session.status.pending_gates`. */
    private fun restoredApproval(gate: PendingGateView): UiApproval? {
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
    private fun restoredAsk(gate: PendingGateView): UiAsk? {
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
        if (questions.isEmpty()) return null
        return UiAsk(
            requestId = gate.requestId,
            callId = prompt.callId,
            questions = questions,
            requestedAtMs = 0L,
        )
    }

    private fun warn(message: String) {
        DiagLog.w("ask", "ask_warning", message)
    }
}

/** Pending approvals in receipt order; `AgentChatUiState.approval` is the head. */
private fun effectiveApprovals(state: AgentChatUiState): List<UiApproval> =
    state.pendingApprovals.ifEmpty { listOfNotNull(state.approval) }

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
}

internal fun pendingGateProbeDecision(result: SessionStatusResult?): PendingGateProbeDecision =
    when {
        result?.active != true || result.matched != true -> PendingGateProbeDecision.IGNORE
        !result.running -> PendingGateProbeDecision.RESYNC
        result.pendingGates.isNotEmpty() -> PendingGateProbeDecision.RESTORE_GATES
        else -> PendingGateProbeDecision.KEEP_LIVE_TURN
    }

/** Map a card choice to `approval.respond` params (back-compat `allow`). */
internal fun approvalRespondParams(
    approval: UiApproval,
    choice: ApprovalChoice,
    denyReason: String?,
): ApprovalRespondParams =
    ApprovalRespondParams(
        requestId = approval.requestId,
        allow = choice != ApprovalChoice.DENY,
        alwaysPatterns = if (choice == ApprovalChoice.ALLOW_ALWAYS) approval.alwaysPatterns else emptyList(),
        denyReason = if (choice == ApprovalChoice.DENY) {
            denyReason?.trim()?.takeIf { it.isNotEmpty() }
        } else {
            null
        },
    )

/** Append [approval] unless its requestId is already queued (receipt order). */
internal fun enqueueApproval(queue: List<UiApproval>, approval: UiApproval): List<UiApproval> =
    if (queue.any { it.requestId == approval.requestId }) queue else queue + approval

/** Drop the entry for [requestId]; unknown ids leave the queue unchanged. */
internal fun dequeueApproval(queue: List<UiApproval>, requestId: String): List<UiApproval> =
    queue.filterNot { it.requestId == requestId }

/** Drop entries bound to [callId] (e.g. resolved by a tool result); blank callId is a no-op. */
internal fun removeApprovalsForCall(queue: List<UiApproval>, callId: String): List<UiApproval> =
    if (callId.isBlank()) queue else queue.filterNot { it.callId == callId }

/** Pending asks in receipt order; [AgentChatUiState.ask] is the head. */
private fun effectiveAsks(state: AgentChatUiState): List<UiAsk> =
    state.pendingAsks.ifEmpty { listOfNotNull(state.ask) }

/** Append [ask] unless its requestId is already queued (receipt order). */
internal fun enqueueAsk(queue: List<UiAsk>, ask: UiAsk): List<UiAsk> =
    if (queue.any { it.requestId == ask.requestId }) queue else queue + ask

/** Drop the ask entry for [requestId]; unknown ids leave the queue unchanged. */
internal fun dequeueAsk(queue: List<UiAsk>, requestId: String): List<UiAsk> =
    queue.filterNot { it.requestId == requestId }

/** Drop asks bound to [callId] (e.g. resolved by a tool result); blank callId is a no-op. */
internal fun removeAsksForCall(queue: List<UiAsk>, callId: String): List<UiAsk> =
    if (callId.isBlank()) queue else queue.filterNot { it.callId == callId }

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
