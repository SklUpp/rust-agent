package dev.aragent.agent

import android.util.Log
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonArray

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
            requestedAtMs = System.currentTimeMillis(),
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
            state.update {
                it.copy(
                    ask = UiAsk(requestId = requestId, callId = callId, questions = questions, requestedAtMs = System.currentTimeMillis()),
                    askSubmitting = false,
                )
            }
        } else {
            // No parsable questions: no card can be shown, so cancel
            // immediately instead of leaving the engine waiting.
            Log.w(TAG, "ask.requested with no parsable questions; cancelling request_id=$requestId")
            launchAskResponse(requestId, emptyList(), cancelled = true)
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
                buildJsonObject {
                    put("request_id", approval.requestId)
                    put("allow", allow)
                },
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

    /** Answer the pending `ask` prompt (mirrors respondApproval). */
    fun respondAsk(answers: List<UiAskAnswer>, cancelled: Boolean) {
        val snapshot = state.value
        val ask = snapshot.ask ?: return
        if (snapshot.askSubmitting) return
        state.update { it.copy(askSubmitting = true) }
        launchAskResponse(ask.requestId, answers, cancelled)
    }

    fun launchAskResponse(requestId: String, answers: List<UiAskAnswer>, cancelled: Boolean) {
        scope.launch {
            val response = sendRequest(
                "ask.respond",
                buildJsonObject {
                    put("request_id", requestId)
                    put("cancelled", cancelled)
                    putJsonArray("answers") {
                        answers.forEach { answer ->
                            add(
                                buildJsonObject {
                                    put("id", answer.id)
                                    putJsonArray("selected_options") {
                                        answer.selectedOptions.forEach { add(JsonPrimitive(it)) }
                                    }
                                    val custom = answer.customInput.trim()
                                    if (custom.isNotEmpty()) {
                                        put("custom_input", custom)
                                    }
                                },
                            )
                        }
                    }
                },
            )
            val ok = response.boolOrNull("ok") == true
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
                    it.copy(askSubmitting = false, error = responseError(response))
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
