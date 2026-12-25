package dev.aragent.agent

import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.json.boolOrNull
import dev.aragent.core.json.doubleOrNull
import dev.aragent.core.json.longOrNull
import dev.aragent.core.json.objectOrNull
import dev.aragent.core.json.stringOrNull
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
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

    fun onApprovalRequested(event: JsonObject) {
        val requestId = event.stringOrNull("request_id") ?: return
        val callId = event.stringOrNull("call_id").orEmpty()
        val tool = event.stringOrNull("tool") ?: "tool"
        val summary = event.stringOrNull("summary") ?: ""
        val eventArgs = event.objectOrNull("arguments")?.toString().orEmpty()
        val args = eventArgs.ifBlank { toolArgs(callId) }
        val approval = UiApproval(
            requestId = requestId,
            tool = tool,
            summary = summary,
            callId = callId,
            args = args,
            requestedAtMs = event.longOrNull("ts") ?: System.currentTimeMillis(),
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

    init {
        // External clears (session switch/reset/disconnect/new turn in the
        // VM copies ask=null directly) must invalidate in-flight responses
        // exactly like a newer ask does — otherwise a late failure would
        // resurrect the old ask into the new state (review blocker).
        scope.launch {
            var previousAskId: String? = null
            state.collect { snapshot ->
                val currentAskId = snapshot.ask?.requestId
                if (previousAskId != null && currentAskId == null && askGeneration != optimisticClearGeneration) {
                    askGeneration++
                }
                previousAskId = currentAskId
            }
        }
    }

    fun onAskRequested(event: JsonObject) {
        val requestId = event.stringOrNull("request_id") ?: return
        val callId = event.stringOrNull("call_id").orEmpty()
        val rawQuestions = event["questions"] as? kotlinx.serialization.json.JsonArray
        val questions = rawQuestions?.mapNotNull { element ->
            val obj = element as? JsonObject ?: return@mapNotNull null
            val qid = obj.stringOrNull("id") ?: return@mapNotNull null
            val qtext = obj.stringOrNull("question") ?: return@mapNotNull null
            val rawOptions = obj["options"] as? kotlinx.serialization.json.JsonArray
            val options = rawOptions?.mapNotNull { opt ->
                val o = opt as? JsonObject ?: return@mapNotNull null
                val label = o.stringOrNull("label") ?: return@mapNotNull null
                UiAskOption(
                    label = label,
                    description = o.stringOrNull("description").orEmpty(),
                    preview = o.stringOrNull("preview").orEmpty(),
                )
            }.orEmpty()
            UiAskQuestion(
                id = qid,
                question = qtext,
                header = obj.stringOrNull("header").orEmpty(),
                options = options,
                multi = obj.boolOrNull("multi") ?: false,
                recommended = obj.doubleOrNull("recommended")?.toInt(),
            )
        }.orEmpty()
        if (questions.isNotEmpty()) {
            askGeneration++
            state.update {
                it.copy(
                    ask = UiAsk(requestId = requestId, callId = callId, questions = questions, requestedAtMs = event.longOrNull("ts") ?: System.currentTimeMillis()),
                    askSubmitting = false,
                )
            }
        } else {
            // No parsable questions: no card can be shown, so cancel
            // immediately instead of leaving the engine waiting.
            AragentLog.w(TAG, "ask.requested with no parsable questions; cancelling request_id=$requestId")
            askGeneration++
            launchAskResponse(requestId, emptyList(), cancelled = true, generation = askGeneration)
        }
    }

    fun respondApproval(allow: Boolean) {
        val snapshot = state.value
        val approval = snapshot.approval ?: return
        if (snapshot.approvalSubmitting) return
        state.update { it.copy(approvalSubmitting = true) }
        scope.launch {
            val response = sendRequest(
                "approval.respond",
                Json.encodeToJsonElement(ApprovalRespondParams(requestId = approval.requestId, allow = allow)).jsonObject,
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
        optimisticClearGeneration = generation
        state.update { it.copy(ask = null, askSubmitting = false) }
        launchAskResponse(ask.requestId, answers, cancelled, restoreOnError = ask, generation = generation, sessionId = sessionId, captureSession = true)
    }

    fun launchAskResponse(requestId: String, answers: List<UiAskAnswer>, cancelled: Boolean, restoreOnError: UiAsk? = null, generation: Long = -1L, sessionId: String? = null, captureSession: Boolean = false) {
        scope.launch {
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
                AragentLog.w(TAG, "ask.respond stale generation=$generation session=$sessionId request_id=$requestId; ignoring")
                return@launch
            }
            if (ok || responseErrorCode(response) == "NotFound") {
                state.update { state ->
                    if (state.ask?.requestId == requestId) {
                        state.copy(ask = null, askSubmitting = false)
                    } else {
                        state.copy(askSubmitting = false)
                    }
                }
            } else {
                state.update {
                    if (restoreOnError != null && it.ask == null) {
                        it.copy(ask = restoreOnError, askSubmitting = false, error = responseError(response))
                    } else {
                        it.copy(askSubmitting = false, error = responseError(response))
                    }
                }
            }
        }
    }

    private companion object {
        const val TAG = "AragentAgent"
    }
}

/** Append [approval] unless its requestId is already queued (receipt order). */
internal fun enqueueApproval(queue: List<UiApproval>, approval: UiApproval): List<UiApproval> =
    if (queue.any { it.requestId == approval.requestId }) queue else queue + approval

/** Drop the entry for [requestId]; unknown ids leave the queue unchanged. */
internal fun dequeueApproval(queue: List<UiApproval>, requestId: String): List<UiApproval> =
    queue.filterNot { it.requestId == requestId }

/** Drop entries bound to [callId] (e.g. resolved by a tool result); blank callId is a no-op. */
internal fun removeApprovalsForCall(queue: List<UiApproval>, callId: String): List<UiApproval> =
    if (callId.isBlank()) queue else queue.filterNot { it.callId == callId }
