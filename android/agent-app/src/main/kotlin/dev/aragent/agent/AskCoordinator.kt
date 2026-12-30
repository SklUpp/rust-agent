package dev.aragent.agent

import dev.aragent.core.diagnostics.DiagLog
import dev.aragent.core.json.boolOrNull
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.serialization.json.encodeToJsonElement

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
        state.update { it.copy(approvalSubmitting = true) }
        scope.launch {
            val response = sendRequest(
                "approval.respond",
                Json.encodeToJsonElement(approvalRespondParams(approval, choice, denyReason)).jsonObject,
            )
            val resolved = response.boolOrNull("ok") == true || responseErrorCode(response) == "NotFound"
            if (resolved) {
                state.update { state ->
                    val effective = state.pendingApprovals.ifEmpty { listOfNotNull(state.approval) }
                    val queued = dequeueApproval(effective, approval.requestId)
                    state.copy(
                        pendingApprovals = queued,
                        approval = queued.firstOrNull(),
                        approvalSubmitting = false,
                    )
                }
                onApprovalResolved(approval)
            } else {
                state.update {
                    it.copy(approvalSubmitting = false, error = responseError(response))
                }
            }
        }
    }

    /** Stop = deny every pending approval in the queue. */
    fun stopApprovals() {
        if (state.value.approvalSubmitting) return
        val pending = state.value.pendingApprovals.ifEmpty { listOfNotNull(state.value.approval) }
        if (pending.isEmpty()) return
        state.update { it.copy(approvalSubmitting = true) }
        // Clear submitting only once every stop send settles: a new
        // approval arriving mid-stop must not wedge the card, and a
        // sibling failure must not re-enable it while sends fly.
        val inFlight = AtomicInteger(pending.size)
        for (queued in pending) {
            scope.launch {
                val response = sendRequest(
                    "approval.respond",
                    Json.encodeToJsonElement(
                        ApprovalRespondParams(requestId = queued.requestId, allow = false),
                    ).jsonObject,
                )
                val drained = inFlight.decrementAndGet() == 0
                if (response.boolOrNull("ok") == true || responseErrorCode(response) == "NotFound") {
                    state.update { current ->
                        val remaining = dequeueApproval(current.pendingApprovals, queued.requestId)
                        current.copy(
                            pendingApprovals = remaining,
                            approval = remaining.firstOrNull(),
                            approvalSubmitting = if (drained) false else current.approvalSubmitting,
                        )
                    }
                } else {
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

    fun launchAskResponse(requestId: String, answers: List<UiAskAnswer>, cancelled: Boolean, restoreOnError: UiAsk? = null, generation: Long = -1L, sessionId: String? = null, captureSession: Boolean = false, suppressOutcome: Boolean = false) {
        scope.launch {
            try {
                val response = sendRequest(
                    "ask.respond",
                    Json.encodeToJsonElement(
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
                    ).jsonObject,
                )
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
            } finally {
                // Every exit (normal, stale, suppressed, cancellation,
                // throwing sendRequest): never leak the in-flight
                // marker into later asks (review nit).
                clearInFlightAsk(requestId)
            }
        }
    }

    private fun warn(message: String) {
        DiagLog.w("ask", "ask_warning", message)
    }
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
