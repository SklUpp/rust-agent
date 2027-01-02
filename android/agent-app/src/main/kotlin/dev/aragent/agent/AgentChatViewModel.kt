package dev.aragent.agent

import android.content.res.Resources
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
import dev.aragent.core.chatui.atToken
import dev.aragent.core.chatui.effectiveThinkingLevels
import dev.aragent.core.chatui.normalizeCustomThinkingLevel
import dev.aragent.core.chatui.quoteMessageInput
import dev.aragent.core.chatui.resolveCurrentThinkingLevel
import dev.aragent.core.chatui.ChatStatusKind
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ToolRun
import dev.aragent.core.diagnostics.DiagLog
import dev.aragent.core.json.boolOrNull
import dev.aragent.core.json.longOrNull
import dev.aragent.core.json.objectOrNull
import dev.aragent.core.json.stringOrNull
import dev.aragent.core.routerui.RouterUiState
import java.nio.ByteBuffer
import java.nio.CharBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.nio.charset.CharsetDecoder
import java.nio.charset.CoderResult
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
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.flow.updateAndGet
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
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
    /** Subject-derived patterns an "allow always" decision remembers. */
    val alwaysPatterns: List<String> = emptyList(),
    /** Short subagent session id when raised inside a subagent; null at top level. */
    val origin: String? = null,
    val tier: ApprovalTier = ApprovalTier.Routine,
)

/** One drill-in level: session [parentId] whose task card opened [childId]. */
data class DrillInContext(
    val parentId: String,
    val childId: String,
    val roleLabel: String,
)

/** Bounded preview of files a rewind would restore (`session.rewind_preview`). */
data class RewindPreviewData(
    val diff: String,
    val truncated: Boolean,
    val skippedNestedRepos: List<String> = emptyList(),
)

/** Settles every still-running tool row as a benign cancelled skip, so a
 *  live disconnect matches the reopened snapshot (which maps unfinished
 *  tool rows to `Cancelled`). */
internal fun settleRunningTools(timeline: List<ChatTimelineItem>): List<ChatTimelineItem> =
    timeline.map { entry ->
        if (entry is ChatTimelineItem.Tool && entry.tool.running) {
            val tool = entry.tool
            ChatTimelineItem.Tool(
                tool.copy(
                    running = false,
                    isError = true,
                    errorCode = "Cancelled",
                    partialOutput = "",
                    argsPreview = "",
                    finishedAt = tool.finishedAt ?: tool.startedAt,
                ),
            )
        } else {
            entry
        }
    }


/** Custom level surviving a model switch: dropped when the landed
 *  ladder declares levels it is not part of, or when it merely
 *  echoes the built-in "high". No ladder = cannot judge = kept. */
internal fun keptCustomLevel(normalizedCustom: String?, levels: List<String>): String? = when {
    normalizedCustom == null -> null
    levels.isEmpty() -> normalizedCustom
    normalizedCustom !in levels -> null
    normalizedCustom == "high" -> null
    else -> normalizedCustom
}

/** Effective level after a switch: stay on a still-valid current
 *  level, else a kept custom, else the built-in fallback ("high"
 *  when a stale custom was dropped, else the first ladder level). */
internal fun resolvedThinkingLevel(
    state: AgentChatUiState,
    normalizedCustom: String?,
    customKept: String?,
    levels: List<String>,
): String? {
    val current = state.thinkingLevel?.trim()?.takeIf { it.isNotEmpty() }
    val customStale = normalizedCustom != null &&
        levels.isNotEmpty() &&
        normalizedCustom !in levels
    val fallbackHigh = if ("high" in levels) "high" else levels.firstOrNull()
    return when {
        current != null && current in levels -> current
        customKept != null -> customKept
        levels.isEmpty() -> normalizedCustom
        customStale -> fallbackHigh
        normalizedCustom == "high" && "high" in levels -> "high"
        else -> levels.firstOrNull()
    }
}



/** Inputs for [stateAfterSendFailure] besides the current state. */
internal data class SendFailureRestore(
    val sessionId: String,
    val queuedWhileRunning: Boolean,
    val text: String,
    val attachments: List<UiAttachment>,
    val optimisticId: String,
    val errorText: String,
)

/** Failed `turn.prompt` restore (pure): session-guarded draft/stats
 *  restore plus optimistic-bubble removal for a non-queued send. A
 *  session switch while the RPC was in flight leaves state
 *  untouched instead of restoring into the new session's composer. */
internal fun stateAfterSendFailure(
    state: AgentChatUiState,
    restore: SendFailureRestore,
): AgentChatUiState {
    if (state.sessionId != restore.sessionId) return state
    val restoredInput = when {
        state.input.isBlank() -> restore.text
        state.input.trim() == restore.text -> state.input
        else -> "${restore.text}\n\n${state.input}"
    }
    val restoredStats = if (restore.queuedWhileRunning) {
        state.sessionStats
    } else {
        state.sessionStats?.copy(
            userMessages = (state.sessionStats.userMessages - 1).coerceAtLeast(0),
        )
    }
    val combinedAttachments = restore.attachments + state.pendingAttachments
    val restoredAttachments = combinedAttachments.take(AttachmentLimitState.maxAttachments)
    val errorText = restore.errorText
    val restoreError = if (combinedAttachments.size > AttachmentLimitState.maxAttachments) {
        "$errorText (some attachments could not be restored: limit ${AttachmentLimitState.maxAttachments})"
    } else {
        errorText
    }
    return if (restore.queuedWhileRunning) {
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
            retryWait = null,
            phase = UiPhase.Ready,
            error = restoreError,
            pendingAttachments = restoredAttachments,
            sessionStats = restoredStats,
            timeline = state.timeline.filterNot {
                it is ChatTimelineItem.Message && it.message.id == restore.optimisticId
            },
        )
    }
}

/** Staged files orphaned by a queued-prompt drop (pure): with
 *  `restoreToDraft=false` every chip attachment is orphaned; with
 *  restore, only the attachments past the per-message cap (trimmed
 *  from the restored composer list) are. Files still kept in the
 *  composer are never reported. */
internal fun orphanedStagedAttachmentsAfterDrop(
    chipAttachments: List<UiAttachment>,
    pendingBefore: List<UiAttachment>,
    keptPending: List<UiAttachment>,
    restoreToDraft: Boolean,
): List<UiAttachment> {
    val keptPaths = keptPending
        .mapNotNull { it.stagedPath.takeIf { path -> path.isNotBlank() } }
        .toSet()
    val candidates = if (restoreToDraft) {
        (chipAttachments + pendingBefore).drop(AttachmentLimitState.maxAttachments)
    } else {
        chipAttachments
    }
    return candidates.filter {
        it.stagedPath.isNotBlank() && it.stagedPath !in keptPaths
    }
}

/** Staged files to delete after a failed `turn.prompt` (pure): same
 *  session — orphans past the restore cap among the failed send's
 *  attachments plus whatever was pending at failure; after a session
 *  switch — only the failed send's own attachments, never the pending
 *  list captured at failure (it belongs to the now-active session's
 *  composer/draft store and must survive). Paths still kept in the
 *  composer are never reported. */
internal fun stagedAttachmentsAfterSendFailure(
    attachments: List<UiAttachment>,
    pendingBefore: List<UiAttachment>,
    keptPending: List<UiAttachment>,
    sessionMatched: Boolean,
): List<UiAttachment> {
    val keptPaths = keptPending
        .mapNotNull { it.stagedPath.takeIf { path -> path.isNotBlank() } }
        .toSet()
    val candidates = if (sessionMatched) attachments + pendingBefore else attachments
    return candidates.filter {
        it.stagedPath.isNotBlank() && it.stagedPath !in keptPaths
    }
}

/** Merges journaled live attachments with the VM's local copies
 *  (optimistic bubble / queued chip, which hold the staged
 *  references): an empty `dataBase64` — the staged case, where the
 *  local copy only carries `stagedPath` and the host deletes the
 *  staging file after acceptance — is filled from the matching
 *  counterpart, in either direction, so large attachments stay
 *  previewable in the live session. Matching is by staged path,
 *  then index (kind/mime compatible), then name+kind+mime; local
 *  attachments the journal did not list are kept. Pure. */
private fun Attachment.toChatAttachmentOrNull(): ChatAttachment? =
    if (kind.isBlank() || mime.isBlank()) {
        null
    } else {
        ChatAttachment(
            kind = kind,
            mime = mime,
            name = name.orEmpty(),
            dataBase64 = if (dataBase64 == ELIDED_ATTACHMENT_DATA) "" else dataBase64,
            stagedPath = stagedPath.orEmpty(),
        )
    }

private fun matchingAttachmentIndex(
    existing: List<ChatAttachment>,
    liveAtt: ChatAttachment,
    index: Int,
    used: Set<Int>,
): Int? {
    val stagedIndex = existing.indices.firstOrNull { i ->
        i !in used && liveAtt.stagedPath.isNotBlank() && existing[i].stagedPath == liveAtt.stagedPath
    }
    val atIndex = existing.getOrNull(index)
    val kindMimeMatches = atIndex?.kind == liveAtt.kind && atIndex?.mime == liveAtt.mime
    val indexMatches = atIndex != null && index !in used && kindMimeMatches
    return when {
        stagedIndex != null -> stagedIndex
        indexMatches -> index
        else -> existing.indices.firstOrNull { i ->
            i !in used && existing[i].kind == liveAtt.kind &&
                existing[i].mime == liveAtt.mime && existing[i].name == liveAtt.name
        }
    }
}

internal fun mergedUserMessageAttachments(
    existing: List<ChatAttachment>,
    live: List<Attachment>,
): List<ChatAttachment> {
    val liveChat = live.mapNotNull { it.toChatAttachmentOrNull() }
    return when {
        existing.isEmpty() -> liveChat
        liveChat.isEmpty() -> existing
        else -> {
            val used = mutableSetOf<Int>()
            val merged = liveChat.mapIndexed { index, liveAtt ->
                val matchIndex = matchingAttachmentIndex(existing, liveAtt, index, used)
                val match = matchIndex?.let { used += it; existing[it] }
                liveAtt.copy(
                    name = liveAtt.name.ifBlank { match?.name.orEmpty() },
                    dataBase64 = liveAtt.dataBase64.ifBlank { match?.dataBase64.orEmpty() },
                    stagedPath = liveAtt.stagedPath.ifBlank { match?.stagedPath.orEmpty() },
                )
            }
            merged + existing.filterIndexed { idx, _ -> idx !in used }
        }
    }
}

/** Pure approval-queue advance after an acknowledged resolve:
 *  session-guarded, unknown ids leave state untouched. */
internal fun approvalStateAfterResolved(
    state: AgentChatUiState,
    approval: UiApproval,
    sessionId: String?,
    drained: Boolean,
): AgentChatUiState {
    val effective = AskQueues.effectiveApprovals(state)
    val known = effective.any { it.requestId == approval.requestId }
    return if (sessionId != state.sessionId || !known) {
        state
    } else {
        val queued = AskQueues.dequeueApproval(effective, approval.requestId)
        state.copy(
            pendingApprovals = queued,
            approval = queued.firstOrNull(),
            approvalSubmitting = if (drained) false else state.approvalSubmitting,
        )
    }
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

/** Applies a `queue.drop` success for [promptId]: the chip always leaves
 *  the queue; `restoreToDraft=true` returns its text/attachments to the
 *  composer (abort-reconcile keeps that), while mini-bar X passes false
 *  so dropping does not edit the draft. */
internal fun stateAfterQueuedPromptDropped(
    state: AgentChatUiState,
    promptId: String,
    restoreToDraft: Boolean,
): AgentChatUiState {
    val chip = state.queuedPrompts.firstOrNull { it.promptId == promptId }
    val remaining = state.queuedPrompts.filterNot { it.promptId == promptId }
    return when {
        chip == null -> state
        !restoreToDraft -> state.copy(queuedPrompts = remaining)
        else -> {
            val restoredAttachments = chip.attachments + state.pendingAttachments
            state.copy(
                queuedPrompts = remaining,
                input = restoredDraft(state.input, listOf(chip.text)),
                pendingAttachments = restoredAttachments.take(AttachmentLimitState.maxAttachments),
                error = if (
                    chip.attachments.size + state.pendingAttachments.size >
                    AttachmentLimitState.maxAttachments
                ) {
                    "some attachments could not be restored: limit ${AttachmentLimitState.maxAttachments}"
                } else {
                    state.error
                },
            )
        }
    }
}

/** Drill context for opening [childId] from [parentId]; null when the
 *  parent is blank or already the child (no-op cases). Pure. */
internal fun drillContext(parentId: String?, childId: String, roleLabel: String): DrillInContext? =
    if (parentId.isNullOrBlank() || parentId == childId) {
        null
    } else {
        DrillInContext(parentId = parentId, childId = childId, roleLabel = roleLabel)
    }

/** Stack after popping one drill level plus the popped context. Pure. */
internal fun drillStackAfterPop(
    stack: List<DrillInContext>,
): Pair<List<DrillInContext>, DrillInContext?> =
    if (stack.isEmpty()) stack to null else stack.dropLast(1) to stack.last()

/** User choice on an approval card, mapped to `approval.respond` params. */
enum class ApprovalChoice {
    ALLOW,
    ALLOW_ALWAYS,
    DENY,
}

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
    /** Optional muted hint under the question (wire `hint` when present; "" = none). */
    val hint: String = "",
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

/** Persisted key for [AppDestination] (rememberSaveable sync in the screen). */
internal fun appDestinationKey(destination: AppDestination): String = when (destination) {
    AppDestination.Chat -> "chat"
    AppDestination.Sessions -> "sessions"
    AppDestination.Providers -> "providers"
    AppDestination.Diagnostics -> "diagnostics"
    AppDestination.Files -> "files"
    AppDestination.Mcp -> "mcp"
}

/** Inverse of [appDestinationKey]; null/unknown keys fall back to Chat. */
internal fun appDestinationForKey(key: String?): AppDestination = when (key) {
    "sessions" -> AppDestination.Sessions
    "providers" -> AppDestination.Providers
    "diagnostics" -> AppDestination.Diagnostics
    "files" -> AppDestination.Files
    "mcp" -> AppDestination.Mcp
    else -> AppDestination.Chat
}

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
    /** Input tokens of the same last request that produced [cacheReadTokens]. */
    val lastRequestTokensIn: Long? = null,
    val reasoningTokens: Long? = null,
    val totalTokens: Long? = null,
    val cost: Double? = null,
    val premiumRequests: Long? = null,
    val durationMs: Long? = null,
)

/** Builds a finalized assistant bubble from a DTO-decoded live
 *  `assistant.message` (the creation branches). Event model and
 *  usage are authoritative; a null usage leaves token fields null. */
internal fun assistantChatMessage(
    id: String,
    decoded: AgentEvent.AssistantMessage,
    usage: AssistantUsage?,
    fallbackTs: Long,
): ChatMessage = ChatMessage(
    id = id,
    role = "assistant",
    text = decoded.text,
    thinking = decoded.reasoning,
    streaming = false,
    tokensIn = usage?.inputTokens,
    tokensOut = usage?.outputTokens,
    cacheRead = usage?.cacheReadTokens,
    ttftMs = usage?.ttftMs,
    durationMs = usage?.durationMs,
    generationMs = usage?.generationMs,
    cost = usage?.cost,
    premiumRequests = usage?.premiumRequests,
    model = decoded.model?.takeIf { it.isNotBlank() },
    createdAt = decoded.ts.takeIf { it > 0L } ?: fallbackTs,
    seq = decoded.seq,
    turnId = decoded.turnId,
    stepIndex = decoded.stepIndex,
)

/** Finalizes an existing (streaming) assistant bubble from a
 *  DTO-decoded live `assistant.message`: event model and usage win
 *  when present, existing bubble values are retained otherwise. */
internal fun ChatMessage.withFinalAssistantMessage(
    decoded: AgentEvent.AssistantMessage,
    usage: AssistantUsage?,
    fallbackTs: Long,
): ChatMessage = copy(
    text = decoded.text,
    thinking = decoded.reasoning,
    streaming = false,
    tokensIn = usage?.inputTokens ?: tokensIn,
    tokensOut = usage?.outputTokens ?: tokensOut,
    cacheRead = usage?.cacheReadTokens ?: cacheRead,
    ttftMs = usage?.ttftMs ?: ttftMs,
    durationMs = usage?.durationMs ?: durationMs,
    generationMs = usage?.generationMs ?: generationMs,
    cost = usage?.cost ?: cost,
    premiumRequests = usage?.premiumRequests ?: premiumRequests,
    model = decoded.model?.takeIf { it.isNotBlank() } ?: model,
    createdAt = decoded.ts.takeIf { it > 0L } ?: createdAt ?: fallbackTs,
    seq = decoded.seq,
    turnId = turnId.ifBlank { decoded.turnId },
    stepIndex = decoded.stepIndex.takeIf { it > 0 } ?: stepIndex,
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
    val reasoningTokens: Long? = null,
    val ttftMs: Long? = null,
    val durationMs: Long? = null,
    val generationMs: Long? = null,
    val cost: Double? = null,
    val premiumRequests: Long? = null,
    val seqStart: Long? = null,
    val seqEnd: Long? = null,
    val toolCalls: Long? = null,
    val toolErrors: Long? = null,
    val model: String? = null,
)

/** Maps one engine [TurnSummary] to the UI summary shape. Shared by the
 *  snapshot fold and the live turn.finished upsert so both paths carry
 *  identical fields. */
internal fun TurnSummary.toUiTurnSummary(): UiTurnSummary {
    val usage = this.usage
    return UiTurnSummary(
        turnId = turnId,
        status = status,
        startedAt = startedAt,
        finishedAt = finishedAt,
        tokensIn = usage?.inputTokens,
        tokensOut = usage?.outputTokens,
        cacheReadTokens = usage?.cacheReadTokens,
        reasoningTokens = usage?.reasoningTokens,
        ttftMs = usage?.ttftMs,
        durationMs = usage?.durationMs,
        generationMs = usage?.generationMs,
        cost = usage?.cost,
        premiumRequests = usage?.premiumRequests,
        seqStart = seqStart,
        seqEnd = seqEnd,
        toolCalls = toolCalls,
        toolErrors = toolErrors,
        model = model,
    )
}

/** Live `assistant.message`/`session.compacted` context fold: a present
 *  update replaces percent/used/breakdown/window wholesale; a null
 *  update (no context on the frame) leaves the state untouched. The
 *  window is authoritative from the frame — never derived from the
 *  truncated percent. Shared by the live handlers so the rules live
 *  in one tested place. */
internal fun stateWithContextUpdate(
    state: AgentChatUiState,
    update: ContextStateUpdate?,
): AgentChatUiState {
    update ?: return state
    return state.copy(
        contextPercent = update.percent,
        contextUsedTokens = update.usedTokens,
        contextBreakdown = update.breakdown,
        contextWindowTokens = update.window,
    )
}

/** Prompt tokens of ONE provider request, mirroring the engine
 *  `ContextUsage::from_usage` numerator (input + legacy cache-write +
 *  cache-read). Null when the request carried no prompt-side counts
 * at all (nothing provider-reported to record). Per-request only:
 * a turn summary's usage is the Σ across steps and must never feed
 * the context pill. */
@Suppress("ReturnCount")
internal fun promptTokensOf(usage: ModelUsage?): Long? {
    usage ?: return null
    // Prompt-side counts only: an output/reasoning-only usage reports
    // nothing about the prompt that was sent.
    if (
        usage.inputTokens == null &&
        usage.cacheWriteTokens == null &&
        usage.cacheReadTokens == null
    ) {
        return null
    }
    return (usage.inputTokens ?: 0L) +
        (usage.cacheWriteTokens ?: 0L) +
        (usage.cacheReadTokens ?: 0L)
}

/** Records one live `assistant.message` request's prompt tokens as the
 *  last-seen single-request load. A usage-less (or prompt-count-less)
 *  request CLEARS the record: the final reply's load is this request
 *  alone, so a stale earlier-step count must never refresh the pill
 *  at turn end over a live frame that reported no usage. */
internal fun stateWithLastAssistantPrompt(
    state: AgentChatUiState,
    usage: ModelUsage?,
): AgentChatUiState {
    val tokens = promptTokensOf(usage)
    return if (state.lastAssistantPromptTokens == tokens) {
        state
    } else {
        state.copy(lastAssistantPromptTokens = tokens)
    }
}

/** Clears the per-turn last-request prompt tokens at turn/session
 *  boundaries (turn start, new user message, session reset). The
 *  percent/used/breakdown/window context fields stay until the next
 *  live frame replaces them. */
internal fun stateWithoutLastAssistantPrompt(state: AgentChatUiState): AgentChatUiState =
    if (
        state.lastAssistantPromptTokens == null &&
        state.lastRequestCacheReadTokens == null
    ) {
        state
    } else {
        state.copy(
            lastAssistantPromptTokens = null,
            lastRequestCacheReadTokens = null,
        )
    }

/** Whether a failed rewind may resync its snapshot: never while the
 *  local turn is running, and never when the safe status probe reports
 *  a running engine turn. An unknown probe result falls back to the
 *  local idle state. */
internal fun rewindFailureMayResync(
    localRunning: Boolean,
    probedRunning: Boolean?,
): Boolean = !localRunning && probedRunning != true

/** Whether an `mcp.list`/`mcp.refresh` completion still belongs to the
 *  live request and session (stale generations and switched sessions
 *  must not overwrite the current MCP surface). */
internal fun mcpResponseApplies(
    generation: Long,
    currentGeneration: Long,
    expectedSessionId: String?,
    currentSessionId: String?,
): Boolean = generation == currentGeneration && expectedSessionId == currentSessionId

/** Records the cache-read tokens of ONE live `assistant.message` request
 *  (null clears): the top-bar cache fraction must use the last request,
 *  never a turn summary summed across steps. */
internal fun stateWithLastRequestCacheRead(
    state: AgentChatUiState,
    usage: ModelUsage?,
): AgentChatUiState {
    val cacheRead = usage?.cacheReadTokens
    return if (state.lastRequestCacheReadTokens == cacheRead) {
        state
    } else {
        state.copy(lastRequestCacheReadTokens = cacheRead)
    }
}

/** End-of-turn context refresh: on a completed turn, the LAST single
 *  request's prompt tokens (`lastAssistantPromptTokens`, recorded per
 *  live `assistant.message`) recompute percent/used against the
 *  stored engine-reported window, so a context-less final reply still
 *  refreshes the pill with that request's load — never the turn
 *  summary's cross-step Σ. Breakdown is an estimate this fold cannot
 *  supply, so it keeps the live value. Used tokens refresh even while
 *  the window is unknown (a later catalog window can then resolve the
 *  percent); only percent is left untouched without a window. */
@Suppress("ReturnCount")
internal fun stateWithTurnFinishedContext(
    state: AgentChatUiState,
    status: TurnStatus,
): AgentChatUiState {
    if (status != TurnStatus.Completed) return state
    val tokens = state.lastAssistantPromptTokens ?: return state
    val percent = resolvedContextPercent(null, tokens, state.contextWindowTokens)
    return state.copy(
        contextPercent = percent ?: state.contextPercent,
        contextUsedTokens = tokens,
        // The stored breakdown describes the previous token total; once
        // the numerator moves it would sum to a stale value, so drop it
        // until the next engine context frame arrives.
        contextBreakdown = if (tokens == state.contextUsedTokens) state.contextBreakdown else null,
    )
}

/** Volatile context fields cleared at every session reset (new
 *  session, disconnect, reopen): percent/used/breakdown/window plus
 *  the per-turn last-request prompt tokens, so no window or token
 *  count leaks across sessions or model switches. */
internal fun AgentChatUiState.withoutContextState(): AgentChatUiState =
    copy(
        contextPercent = null,
        contextUsedTokens = 0L,
        contextBreakdown = null,
        contextWindowTokens = null,
        lastAssistantPromptTokens = null,
        lastRequestCacheReadTokens = null,
    )

/** Live turn.finished fold: a settled backend [summary] upserts by turn
 *  id (replace in place, else append) so the projector sees it verbatim;
 *  a null summary keeps the existing local-sum fallback list. */
internal fun applyTurnFinishedSummary(
    turnSummaries: List<UiTurnSummary>,
    summary: TurnSummary?,
): List<UiTurnSummary> {
    if (summary == null) return turnSummaries
    val mapped = summary.toUiTurnSummary()
    val index = turnSummaries.indexOfFirst { it.turnId == mapped.turnId }
    if (index < 0) return turnSummaries + mapped
    return turnSummaries.toMutableList().also { it[index] = mapped }
}

data class AgentChatUiState(
    val connecting: Boolean = true,
    val connected: Boolean = false,
    /** Set by user-initiated disconnect; cleared when a connection
     *  (re)establishes. Distinguishes Stopped from Unreachable. */
    val userStopped: Boolean = false,
    val sessionId: String? = null,
    /** Drill-in stack: parent contexts while viewing a subagent child session. */
    val drillStack: List<DrillInContext> = emptyList(),
    val models: List<String> = emptyList(),
    val contextPercent: Int? = null,
    /** Prompt tokens behind [contextPercent] (0 when unknown);
     *  lets the status bar render `<1%` instead of a stuck `0%`
     *  early in a session (the engine percent is truncated). */
    val contextUsedTokens: Long = 0L,
    /** Estimated composition of the current context from the engine's
     *  optional `ContextUsage.breakdown`; null on older payloads. */
    val contextBreakdown: ContextBreakdown? = null,
    /** Engine-reported window behind [contextPercent] from the last
     *  live/snapshot context frame; null until one lands. Authoritative
     *  (carried verbatim), never derived from the truncated percent. */
    val contextWindowTokens: Long? = null,
    /** Prompt tokens of the last live `assistant.message` request
     *  (single-request numerator, engine `ContextUsage::from_usage`);
     *  null until one lands this turn. Cleared at turn/session
     *  boundaries. Never folds turn-summary Σ usage. */
    val lastAssistantPromptTokens: Long? = null,
    /** Cache-read tokens of the last live `assistant.message` request
     *  (single-request numerator for TopBarContextMeter); null until one
     *  lands this turn. Cleared at turn/session boundaries. */
    val lastRequestCacheReadTokens: Long? = null,
    /** True while a manual `session.compact` request is in flight
     *  (single-flight guard for the compact action). */
    val compactionInFlight: Boolean = false,
    /** Last compaction token delta for the success banner; null when none. */
    val compactionFeedback: CompactionFeedback? = null,
    val sessionStats: UiSessionStats? = null,
    val turnSummaries: List<UiTurnSummary> = emptyList(),
    /** Metadata-carrying picker options from the last models.list fetch. */
    val modelOptions: List<ChatModelOption> = emptyList(),
    val model: String = "",
    /** Selected thinking effort for the next prompt; null = unset
     *  (send path falls back to the model's first effective level). */
    val thinkingLevel: String? = null,
    /** Custom free-form thinking level (persisted), forwarded
     *  verbatim as `reasoning_effort` when it is not one of the
     *  current model's extracted levels; null when unset. */
    val customThinkingLevel: String? = null,
    /** Permission mode wire name in force (`yolo` default). */
    val permissionMode: String = "yolo",
    /** `@` autocomplete suggestions for the current draft token. */
    val fileSuggestions: List<String> = emptyList(),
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
    /** All pending asks in receipt order; [ask] is the head. */
    val pendingAsks: List<UiAsk> = emptyList(),
    val askSubmitting: Boolean = false,
    val sessions: List<UiSession> = emptyList(),
    val sessionsLoading: Boolean = false,
    val destination: AppDestination = AppDestination.Chat,
    val sessionBusy: Boolean = false,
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
    /** Ephemeral retry-wait status for the active turn (`turn.retry_wait`);
     *  never journaled, cleared by the next turn event / finish / cancel. */
    val retryWait: UiRetryWait? = null,
    /** Pending apply-scope keys from the latest host `ConfigReloadReport`
     *  (`AtCompaction` / `NextSession`); runtime-derived, never persisted. */
    val configPending: ConfigPendingBadges = ConfigPendingBadges(),
    /** Visible project-hook warnings from the latest applied
     *  `session.status`; runtime-derived, never persisted. */
    val hookWarnings: List<HookWarningUi> = emptyList(),
    /** True when project hooks changed after this session snapshotted
     *  them (NextSession pending badge from `session.status`). */
    val hookPendingNextSession: Boolean = false,
    /** MCP server list surface (destination [AppDestination.Mcp]);
     *  runtime-derived, never persisted. */
    val mcpUiState: McpUiState = McpUiState(),
)

/** MCP destination surface: the last `mcp.list` snapshot (sorted by
 *  server id), the in-flight flag, the last action failure, and the
 *  per-server busy set fencing concurrent toggles/refreshes. */
data class McpUiState(
    val servers: List<McpServerView> = emptyList(),
    val loading: Boolean = false,
    val error: String? = null,
    val busyServerIds: Set<String> = emptySet(),
)

/** Warning classes the MCP screen banners from a server's `warnings`
 *  plus its `rug_pull` flag (pure selection, tested without Android). */
internal enum class McpWarningKind {
    UNTRUSTED,
    RUG_PULL,
    OTHER,
}

/** Stable display order for the server list: sorted by id (Kotlin's
 *  sort is stable, so equal ids keep their wire order). */
internal fun sortedMcpServers(servers: List<McpServerView>): List<McpServerView> =
    servers.sortedBy { it.id }

/** Normalized status key for label mapping (`disabled`/`untrusted`/
 *  `ready`/`error`/`pending_restart`); unknown values pass through. */
internal fun mcpStatusKey(server: McpServerView): String =
    server.status.trim().lowercase()

/** Distinct warning kinds for [server], rug-pull first, then
 *  untrusted, then any other warning code. The `rugPull` flag alone
 *  (no warning entry) still selects the rug-pull banner. */
internal fun mcpWarningKinds(server: McpServerView): List<McpWarningKind> {
    val codes = server.warnings.map { it.code.trim().lowercase() }
    val kinds = mutableListOf<McpWarningKind>()
    if (server.rugPull || "mcp_rug_pull" in codes) kinds += McpWarningKind.RUG_PULL
    if ("mcp_untrusted" in codes) kinds += McpWarningKind.UNTRUSTED
    if (codes.any { it != "mcp_untrusted" && it != "mcp_rug_pull" }) {
        kinds += McpWarningKind.OTHER
    }
    return kinds
}

/** True when [server] offers a Trust action: untrusted, or a
 *  rug-pull that must be re-trusted at its new hash. */
internal fun mcpOffersTrust(server: McpServerView): Boolean =
    !server.trusted || server.rugPull

/** The exact hash a Trust action must present for [server]: the
 *  snapshot's [McpServerView.trustHash], or null when no trust
 *  action is offered or no hash is known (never trust blind). */
internal fun expectedMcpTrustHash(server: McpServerView): String? =
    if (mcpOffersTrust(server)) {
        server.trustHash?.trim()?.takeIf { it.isNotEmpty() }
    } else {
        null
    }

/** Trust fence (pure): only the exact hash shown for an untrusted /
 *  rug-pull server may be trusted — a blank, missing, or stale hash
 *  (the server changed since the snapshot) never trusts. */
internal fun canTrustMcp(server: McpServerView, expectedHash: String?): Boolean =
    mcpOffersTrust(server) &&
        expectedMcpTrustHash(server) != null &&
        expectedHash?.trim() == expectedMcpTrustHash(server)

/** Decodes a raw `mcp.list` result object; null when absent or
 *  malformed (callers surface the generic MCP error, never a
 *  half-trusted list). Lenient about unknown keys (the engine may
 *  add fields ahead of the generated DTOs) but still strict about
 *  required fields — a server missing `id`/`transport` is malformed. */
internal fun decodeMcpListResult(result: JsonObject?): McpListResult? =
    result?.let { element ->
        runCatching { mcpListJson.decodeFromJsonElement<McpListResult>(element) }.getOrNull()
    }

private val mcpListJson = Json { ignoreUnknownKeys = true }

/** Applies a finished `mcp.list` fetch (pure): success replaces the
 *  snapshot (busy flags preserved so in-flight toggles stay fenced);
 *  failure keeps the snapshot, clears loading, and sets [error]. */
internal fun mcpUiStateAfterList(
    current: McpUiState,
    decoded: McpListResult?,
    error: String,
): McpUiState =
    if (decoded == null) {
        current.copy(loading = false, error = error)
    } else {
        McpUiState(
            servers = sortedMcpServers(decoded.servers),
            loading = false,
            busyServerIds = current.busyServerIds,
        )
    }

/** Pure fence for `mcp.trust`: the server must still be in the
 *  current snapshot and [canTrustMcp] must hold for [expectedHash]
 *  (exact hash shown to the user). A missing server or stale hash
 *  refuses before any RPC is sent. */
internal fun canTrustMcpIn(state: McpUiState, serverId: String, expectedHash: String?): Boolean {
    val current = state.servers.firstOrNull { it.id == serverId.trim() } ?: return false
    return canTrustMcp(current, expectedHash)
}

/** Pure reset applied at every session boundary: MCP state is
 *  session-scoped UI surface, so a switch/reopen drops the previous
 *  snapshot (the composition effect refetches on next open). */
internal fun AgentChatUiState.withoutMcpState(): AgentChatUiState =
    if (mcpUiState == McpUiState()) this else copy(mcpUiState = McpUiState())

/** One visible project-hook warning (`session.status` `hook_warnings`
 *  entry: string `code` + `message`). */
data class HookWarningUi(
    val code: String,
    val message: String,
)

/** Parses `hook_warnings` entries from a `session.status` result;
 *  non-object entries and blank code+message pairs are skipped. */
internal fun hookWarningsFromStatus(result: SessionStatusResult): List<HookWarningUi> =
    result.hookWarnings.mapNotNull { element ->
        val obj = element as? JsonObject ?: return@mapNotNull null
        val code = (obj["code"] as? JsonPrimitive)?.contentOrNull.orEmpty()
        val message = (obj["message"] as? JsonPrimitive)?.contentOrNull.orEmpty()
        if (code.isBlank() && message.isBlank()) {
            null
        } else {
            HookWarningUi(code = code, message = message)
        }
    }

/** Applies the hook-warning fields of an authoritatively answered
 *  `session.status` (active + matched only; anything else leaves
 *  state untouched). Pure. */
internal fun withHookWarningsFromStatus(
    state: AgentChatUiState,
    result: SessionStatusResult,
): AgentChatUiState {
    if (!result.active || !result.matched) return state
    val warnings = hookWarningsFromStatus(result)
    val pending = result.hookPendingNextSession == true
    return if (state.hookWarnings == warnings && state.hookPendingNextSession == pending) {
        state
    } else {
        state.copy(hookWarnings = warnings, hookPendingNextSession = pending)
    }
}

/** Applies one answered `session.status` probe (pure): hook warnings
 *  sync only when the probed session is still the active one; a null
 *  result (timeout/RPC failure) leaves state untouched. */
internal fun stateAfterSessionStatusProbe(
    state: AgentChatUiState,
    sessionId: String,
    result: SessionStatusResult?,
): AgentChatUiState =
    if (result != null && state.sessionId == sessionId) {
        withHookWarningsFromStatus(state, result)
    } else {
        state
    }

/** Session-guarded hook-action failure surface (pure): a failed
 *  `hooks.trust` / `hooks.set_enabled` RPC sets the error for
 *  [sessionId] and leaves the hook-warning banner untouched; a stale
 *  completion for a switched-away session applies nothing. */
internal fun hookActionErrorState(
    state: AgentChatUiState,
    sessionId: String,
    message: String,
): AgentChatUiState =
    if (state.sessionId == sessionId) state.copy(error = message) else state

/** Pre-reopen fence for `hooks.trust` (pure): while a turn runs, a
 *  session op is in flight, or a turn RPC is outstanding, the banner
 *  stays — the live actor still holds the untrusted snapshot. */
internal fun hookTrustReopenEligible(
    state: AgentChatUiState,
    inFlightTurnRpcs: Int,
): Boolean = !state.running && !state.sessionBusy && inFlightTurnRpcs == 0

/** Post-reopen banner decision (pure): cleared only when the reopened
 *  session is still [sessionId] and reported no error; a failed reopen
 *  leaves the banner visible. */
internal fun hookTrustReopenClearedBanner(
    state: AgentChatUiState,
    sessionId: String,
): Boolean = state.sessionId == sessionId && state.error == null

/** Staged files orphaned by the cancel reconcile (pure): vanished
 *  known chips' attachments plus the pre-reconcile pending list, past
 *  the per-message cap. Suppressed entirely when the reconcile landed
 *  on a different session than [sessionId] — the candidates belong to
 *  the old session's queue/draft and must never be deleted from under
 *  the new session. */
internal fun stagedAttachmentsAfterCancelReconcile(
    beforeState: AgentChatUiState,
    updatedSessionId: String?,
    sessionId: String,
    serverQueue: List<UiQueuedPrompt>,
    knownPromptIds: Set<String>,
): List<UiAttachment> {
    if (beforeState.sessionId != sessionId || updatedSessionId != sessionId) return emptyList()
    val vanished = beforeState.queuedPrompts.filter { chip ->
        chip.promptId in knownPromptIds &&
            serverQueue.none { it.promptId == chip.promptId }
    }
    return (vanished.flatMap { it.attachments } + beforeState.pendingAttachments)
        .drop(AttachmentLimitState.maxAttachments)
}

/** Ephemeral (`turn.retry_wait`) retry status; [deadlineMs] anchors the
 *  planned sleep to local receipt time so countdowns ignore clock skew. */
data class UiRetryWait(
    val attempt: Int,
    val delayMs: Long,
    val deadlineMs: Long,
    val reason: String,
    val turnId: String = "",
)

/** Pending config keys from a host `ConfigReloadReport` awaiting their
 *  apply boundary. `OnModelSwitch` keys never enter (they apply at the
 *  user's model switch); the state is derived at runtime and never
 *  persisted. */
data class ConfigPendingBadges(
    val atCompaction: List<String> = emptyList(),
    val nextSession: List<String> = emptyList(),
    /** Restart-scoped keys (web.*, embeddings.*): effective only
     *  after the app process restarts; survive every session-level
     *  boundary. */
    val restart: List<String> = emptyList(),
    /** Turn footer the badge block anchors under (chat order); null
     *  = accepted before any footer existed, renders after the first
     *  footer that appears. */
    val anchorTurnId: String? = null,
) {
    val isEmpty: Boolean
        get() = atCompaction.isEmpty() && nextSession.isEmpty() && restart.isEmpty()
}

/** Boundary at which pending config keys become effective. */
internal enum class ConfigReloadBoundary {
    Compaction,
    Rewind,
    SessionReopen,
}

private fun JsonElement?.configKeyList(): List<String> =
    (this as? JsonArray)
        ?.mapNotNull { (it as? JsonPrimitive)?.takeIf { primitive -> primitive.isString }?.contentOrNull }
        ?.filter { it.isNotBlank() }
        ?.distinct()
        .orEmpty()

/** Parses the pending-scope split from a bare `ConfigReloadReport` or a
 *  full `config.patch` result envelope (`{report, warnings, config}`).
 *  `on_model_switch_keys` and live keys are deliberately ignored. */
internal fun configPendingBadgesFromReport(report: JsonObject?): ConfigPendingBadges {
    if (report == null) return ConfigPendingBadges()
    val payload = (report["report"] as? JsonObject) ?: report
    return ConfigPendingBadges(
        atCompaction = payload["at_compaction_keys"].configKeyList(),
        nextSession = payload["next_session_keys"].configKeyList(),
        restart = payload["restart_keys"].configKeyList(),
    )
}

/** Folds a new reload report into the accumulated pending keys; pending
 *  keys stay visible until their apply boundary clears them. Inputs are
 *  not mutated, and a live-only or model-switch-only report leaves the
 *  accumulated badges untouched. */
internal fun mergeConfigPendingBadges(
    current: ConfigPendingBadges,
    report: JsonObject?,
    anchorTurnId: String? = null,
): ConfigPendingBadges {
    val incoming = configPendingBadgesFromReport(report)
    val atCompaction = (current.atCompaction + incoming.atCompaction).distinct()
    val nextSession = (current.nextSession + incoming.nextSession).distinct()
    val restart = (current.restart + incoming.restart).distinct()
    val unchanged = incoming.isEmpty ||
        (atCompaction == current.atCompaction && nextSession == current.nextSession &&
            restart == current.restart)
    if (unchanged) return current
    // NOTE (follow-up): the host report is a per-patch delta (keys
    // only), so reverting a key to its latched value keeps its badge
    // until the boundary; full reconciliation needs host values.
    return ConfigPendingBadges(
        atCompaction = atCompaction,
        nextSession = nextSession,
        restart = restart,
        anchorTurnId = anchorTurnId ?: current.anchorTurnId,
    )
}

/** Applies one apply-boundary transition to the pending badge state. */
internal fun configPendingAfterBoundary(
    current: ConfigPendingBadges,
    boundary: ConfigReloadBoundary,
): ConfigPendingBadges = when (boundary) {
    ConfigReloadBoundary.Compaction,
    ConfigReloadBoundary.Rewind,
    -> if (current.atCompaction.isEmpty()) current else current.copy(atCompaction = emptyList())
    // Session reopen does not restart the process: restart-scoped
    // keys stay pending (with their anchor; nothing else survives).
    ConfigReloadBoundary.SessionReopen -> if (current.restart.isEmpty()) {
        ConfigPendingBadges()
    } else {
        ConfigPendingBadges(restart = current.restart, anchorTurnId = current.anchorTurnId)
    }
}

/** Event-driven pending transitions: a durable `session.compacted` or
 *  `session.rewound` is an `AtCompaction` boundary; every other event
 *  leaves the badges untouched (session reopen is an RPC/state path). */
internal fun configPendingAfterEvent(
    current: ConfigPendingBadges,
    event: AgentEvent,
): ConfigPendingBadges = when (event) {
    is AgentEvent.ContextCompacted -> configPendingAfterBoundary(current, ConfigReloadBoundary.Compaction)
    is AgentEvent.ContextMasked -> configPendingAfterBoundary(current, ConfigReloadBoundary.Compaction)
    is AgentEvent.SessionRewound -> configPendingAfterBoundary(current, ConfigReloadBoundary.Rewind)
    else -> current
}

/** Ephemeral retry-wait transition for one accepted event: `turn.retry_wait`
 *  starts/replaces the visible wait (deadline from local receipt time),
 *  while any later attempt/turn-progress or terminal event supersedes it.
 *  Session housekeeping events and pending approval/ask gates do not.
 *  Pure so the set/clear rules are testable without a runtime. */
internal fun retryWaitAfterEvent(
    current: UiRetryWait?,
    event: AgentEvent,
    nowMs: Long,
): UiRetryWait? = when (event) {
    is AgentEvent.RetryWait -> UiRetryWait(
        attempt = event.attempt,
        delayMs = event.delayMs,
        deadlineMs = nowMs + event.delayMs,
        reason = event.reason,
        turnId = event.turnId,
    )
    is AgentEvent.ApprovalRequested,
    is AgentEvent.AskRequested,
    is AgentEvent.SessionRenamed,
    is AgentEvent.TtsrInjection,
    -> current
    else -> null
}

/**
 * Maps VM state to the status-bar kind, in precedence order:
 * Paused (pending approval/ask) > Working (running/connecting) >
 * Stopped (user called `disconnect()` and not connected) >
 * Unreachable (`!connected` for any other reason — UiPhase.Disconnected/
 * Error paths clear `connected`) > Ready.
 */
internal fun chatStatusKindFor(state: AgentChatUiState): ChatStatusKind = when {
    state.approval != null || state.pendingApprovals.isNotEmpty() ||
        state.ask != null || state.pendingAsks.isNotEmpty() ->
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
    /** Host staging file name for large attachments; empty when inline. */
    val stagedPath: String = "",
) {
    fun toChatAttachment(): ChatAttachment =
        ChatAttachment(kind, mime, name, dataBase64, stagedPath)
}

const val MAX_PENDING_ATTACHMENTS = 4
const val MAX_ATTACHMENT_BYTES = 2 * 1024 * 1024

/** Mirror of engine `MAX_STAGED_ATTACHMENT_BYTES` (staged cap). */
const val MAX_STAGED_ATTACHMENT_BYTES = 16 * 1024 * 1024

/** Ceiling for accepting a hello-advertised staged cap. */
const val MAX_STAGED_ATTACHMENT_CEILING = 64 * 1024 * 1024

/** Attachments larger than this are staged to disk instead of inlined. */
const val STAGED_ATTACHMENT_THRESHOLD_BYTES = 128 * 1024
const val MAX_ATTACHMENT_NAME_CHARS = 255

/** Effective attachment limits: engine-reported via `session.open`,
 *  clamped; defaults mirror engine constants. */
internal object AttachmentLimitState {
    @Volatile
    var maxAttachments: Int = MAX_PENDING_ATTACHMENTS

    @Volatile
    var maxAttachmentBytes: Int = MAX_ATTACHMENT_BYTES

    @Volatile
    var maxAttachmentNameChars: Int = MAX_ATTACHMENT_NAME_CHARS

    @Volatile
    var maxStagedAttachmentBytes: Int = MAX_STAGED_ATTACHMENT_BYTES
}
private val SUPPORTED_IMAGE_MIMES = setOf("image/png", "image/jpeg", "image/webp", "image/gif")

private const val STAGED_VALIDATE_CHUNK_BYTES = 16 * 1024
private const val SNIFF_HEAD_BYTES = 16 * 1024
private const val SNIFF_MAGIC_BYTES = 12
private const val MAX_TRUNCATED_UTF8_TAIL = 3

/** Raw tool-args memory budget: arguments beyond this are cut (marker
 *  appended) so a long-running session spawning thousands of tools
 *  cannot hold arbitrary argument blobs in [knownToolCalls]. */
private const val MAX_KNOWN_TOOL_ARGS_CHARS = 8 * 1024
private const val MAX_KNOWN_TOOL_CALLS = 512

/** One picked attachment without its content yet: display name and
 *  resolver-reported mime (sniffing happens while streaming). */
data class PickedMeta(val name: String, val mime: String)

/** Sniffed content kind of a picked stream, from magic bytes first
 *  and resolver mime as tie-break; null means undecidable/binary. */
internal enum class PickedKind { IMAGE_PNG, IMAGE_JPEG, IMAGE_WEBP, IMAGE_GIF, TEXT, JSON, BINARY }

@Suppress("MagicNumber")
private val PNG_MAGIC = intArrayOf(0x89, 0x50, 0x4E, 0x47)
@Suppress("MagicNumber")
private val JPEG_MAGIC = intArrayOf(0xFF, 0xD8, 0xFF)
@Suppress("MagicNumber")
private val GIF_MAGIC = intArrayOf(0x47, 0x49, 0x46, 0x38)
private const val RIFF_MAGIC_SIZE = 12
private const val UTF8_MASK = 0xFF

@Suppress("CyclomaticComplexMethod", "MagicNumber")
internal fun sniffPickedKind(magic: ByteArray, resolverMime: String): PickedKind {
    fun startsWith(expected: IntArray): Boolean =
        magic.size >= expected.size &&
            expected.indices.all { idx -> (magic[idx].toInt() and UTF8_MASK) == expected[idx] }
    val cleanMime = resolverMime.trim().lowercase()
    return when {
        startsWith(PNG_MAGIC) -> PickedKind.IMAGE_PNG
        startsWith(JPEG_MAGIC) -> PickedKind.IMAGE_JPEG
        startsWith(GIF_MAGIC) -> PickedKind.IMAGE_GIF
        magic.size >= RIFF_MAGIC_SIZE &&
            startsWith(intArrayOf(0x52, 0x49, 0x46, 0x46)) &&
            magic[8] == 'W'.code.toByte() && magic[9] == 'E'.code.toByte() &&
            magic[10] == 'B'.code.toByte() && magic[11] == 'P'.code.toByte() ->
            PickedKind.IMAGE_WEBP
        cleanMime == "application/json" -> PickedKind.JSON
        cleanMime.startsWith("text/") -> PickedKind.TEXT
        cleanMime in SUPPORTED_IMAGE_MIMES -> when (cleanMime) {
            "image/png" -> PickedKind.IMAGE_PNG
            "image/jpeg" -> PickedKind.IMAGE_JPEG
            "image/webp" -> PickedKind.IMAGE_WEBP
            else -> PickedKind.IMAGE_GIF
        }
        else -> PickedKind.BINARY
    }
}

internal fun pickedMimeFor(kind: PickedKind): String = when (kind) {
    PickedKind.IMAGE_PNG -> "image/png"
    PickedKind.IMAGE_JPEG -> "image/jpeg"
    PickedKind.IMAGE_WEBP -> "image/webp"
    PickedKind.IMAGE_GIF -> "image/gif"
    PickedKind.JSON -> "application/json"
    PickedKind.TEXT -> "text/plain"
    PickedKind.BINARY -> "application/octet-stream"
}

/** True only for valid UTF-8 with no NUL bytes (binary sentinel).
 *  A truncated trailing multi-byte sequence is tolerated when
 *  [allowTruncatedTail] (head-of-stream classification): the final
 *  decode must end in UNDERFLOW with at most
 *  [MAX_TRUNCATED_UTF8_TAIL] undecoded bytes left. Malformed or
 *  unmappable input is rejected even when few bytes remain — the
 *  decoder may report that as a [CoderResult] instead of throwing,
 *  so the result is always checked (never the remaining count
 *  alone). */
@Suppress("ReturnCount")
internal fun isTextLikeBytes(bytes: ByteArray, allowTruncatedTail: Boolean = false): Boolean {
    if (bytes.any { it == 0.toByte() }) return false
    val decoder = StandardCharsets.UTF_8.newDecoder()
        .onMalformedInput(CodingErrorAction.REPORT)
        .onUnmappableCharacter(CodingErrorAction.REPORT)
    val input = ByteBuffer.wrap(bytes)
    // UTF-8 yields at most one char per byte, so this never fills;
    // the overflow loop keeps the decode correct regardless.
    val out = CharBuffer.allocate(bytes.size + 1)
    return try {
        var result = CoderResult.UNDERFLOW
        do {
            out.clear()
            result = decoder.decode(input, out, false)
            if (result.isMalformed() || result.isUnmappable()) return false
        } while (result.isOverflow())
        if (!result.isUnderflow()) return false
        if (allowTruncatedTail) {
            input.remaining() <= MAX_TRUNCATED_UTF8_TAIL
        } else {
            !input.hasRemaining()
        }
    } catch (_: CharacterCodingException) {
        false
    }
}

/** Streaming UTF-8 validity check for staged text files: valid
 *  UTF-8 with no NUL bytes, decoded incrementally so peak memory
 *  stays O(chunkSizeBytes). Only an incomplete trailing multi-byte
 *  sequence (UNDERFLOW with `endOfInput=false`, at most
 *  [MAX_TRUNCATED_UTF8_TAIL] bytes) is carried into the next chunk;
 *  malformed/unmappable input fails at once, and the tail is
 *  re-decoded with `endOfInput=true` at EOF, so a sequence split
 *  across a chunk boundary passes while a truncated one fails.
 *  Split out from `validateStagedTextFile` so it is unit-testable
 *  without a staged file. */
private fun containsNulByte(bytes: ByteArray, length: Int): Boolean {
    for (i in 0 until length) {
        if (bytes[i] == 0.toByte()) return true
    }
    return false
}

/** Decodes `input` into `out` until it stops overflowing; returns the
 *  final non-overflow result (UNDERFLOW or an error). */
private fun decodeUntilSettled(
    decoder: CharsetDecoder,
    input: ByteBuffer,
    out: CharBuffer,
    endOfInput: Boolean,
): CoderResult {
    while (true) {
        out.clear()
        val result = decoder.decode(input, out, endOfInput)
        if (!result.isOverflow()) return result
    }
}

private fun flushUntilSettled(decoder: CharsetDecoder, out: CharBuffer): CoderResult {
    while (true) {
        out.clear()
        val result = decoder.flush(out)
        if (!result.isOverflow()) return result
    }
}

@Suppress("ReturnCount", "NestedBlockDepth")
internal fun isValidUtf8TextStream(
    input: InputStream,
    chunkSizeBytes: Int = STAGED_VALIDATE_CHUNK_BYTES,
): Boolean {
    require(chunkSizeBytes > 0) { "chunkSizeBytes must be positive" }
    val decoder: CharsetDecoder = StandardCharsets.UTF_8.newDecoder()
        .onMalformedInput(CodingErrorAction.REPORT)
        .onUnmappableCharacter(CodingErrorAction.REPORT)
    val chunk = ByteArray(chunkSizeBytes)
    // Sized for pending (at most 3 bytes) + one chunk, reused every
    // round: the carry-over never grows, so this stays O(n), not
    // O(n^2) reallocations of an ever-lengthening pending buffer.
    val joined = ByteBuffer.allocate(chunkSizeBytes + MAX_TRUNCATED_UTF8_TAIL)
    // Room for every char `chunkSizeBytes + 3` UTF-8 bytes can
    // yield, so the overflow drain below always makes progress.
    val out = CharBuffer.allocate(chunkSizeBytes + MAX_TRUNCATED_UTF8_TAIL)
    var pending = ByteArray(0)
    return try {
        var read = input.read(chunk)
        while (read >= 0) {
            if (read > 0) {
                if (containsNulByte(chunk, read)) return false
                joined.clear()
                joined.put(pending)
                joined.put(chunk, 0, read)
                joined.flip()
                val result = decodeUntilSettled(decoder, joined, out, false)
                if (!result.isUnderflow()) return false
                val remaining = joined.remaining()
                if (remaining > MAX_TRUNCATED_UTF8_TAIL) return false
                pending = ByteArray(remaining).also { joined.get(it) }
            }
            read = input.read(chunk)
        }
        val tail = ByteBuffer.wrap(pending)
        val tailResult = decodeUntilSettled(decoder, tail, out, true)
        if (!tailResult.isUnderflow() || tail.hasRemaining()) return false
        flushUntilSettled(decoder, out).isUnderflow()
    } catch (_: CharacterCodingException) {
        false
    }
}


class AgentChatViewModel(
    private val runtime: AgentRuntime,
    private val resources: Resources,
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
    private var currentAssistantMessageId: String? = null
    /** Latest observed live turn id; live tool events carry no turn id,
     *  so new/updated tool rows bind to this turn for timeline splits. */
    private var liveTurnId: String = ""
    private val visualDeltas = VisualDeltaBuffer()
    private var visualFlushJob: Job? = null
    private var sessionsRequestGeneration = 0L
    /** Fences overlap between MCP list refreshes and session resets. */
    private var mcpRequestGeneration = 0L
    private val knownToolCalls = mutableMapOf<String, ToolCallInfo>()
    /** Pre-id `tool.arguments_delta` fragments buffered by
     *  `turn_id|attempt|slot` until the provider identity resolves;
     *  dropped when the call binds or the turn finishes. */
    private val pendingPartialArgs = mutableMapOf<String, StringBuilder>()
    // Per-session composer drafts: see DraftStore.
    private val draftStore = DraftStore()
    // Token-tracked owners of the session-busy fence.
    private val sessionBusyOwners = SessionBusyOwners()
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
    // Router/provider/model lifecycle: see RouterSessionController.
    private val routerSession = RouterSessionController(
        runtime = runtime,
        state = _state,
        scope = viewModelScope,
        fetchModelOptions = { fetchModelOptions() },
    )
    // Snapshot timeline projection: see TimelineProjector.
    private val timelineProjector = TimelineProjector()
    // Live-event batch dispatch: see ProtocolEventDecoder.
    private val eventDecoder = ProtocolEventDecoder(
        canAcceptDelta = { canAcceptAssistantDelta(it) },
        appendDelta = { appendAssistantDelta(it) },
        appendReasoning = { appendAssistantReasoning(it) },
        isStaleBatch = { epoch, sessionId -> rewindController.isStaleBatch(epoch, sessionId) },
        applyEvent = { applyEvent(it) },
        onMalformedAsk = { requestId, sessionId -> handleMalformedAsk(requestId, sessionId) },
    ).also { decoder ->
        decoder.appendDeltaMeta = { text, turnId, stepIndex ->
            appendAssistantDelta(text, turnId, stepIndex)
        }
        decoder.appendReasoningMeta = { text, turnId, stepIndex ->
            appendAssistantReasoning(text, turnId, stepIndex)
        }
    }

    private fun saveCurrentDraft() = draftStore.saveCurrent(_state.value)

    private fun savedDraft(sessionId: String): Pair<String, List<UiAttachment>> =
        draftStore.saved(sessionId)

    private fun deleteStagedAttachments(attachments: List<UiAttachment>) {
        attachments.forEach { attachment ->
            attachment.stagedPath.takeIf { it.isNotBlank() }?.let(runtime::deleteStagedAttachment)
        }
    }

    /** Removing a session's draft also drops its staged files; session
     *  switches keep them because draftStore owns cross-session drafts. */
    private fun discardSessionDraft(sessionId: String) {
        deleteStagedAttachments(draftStore.saved(sessionId).second)
        draftStore.remove(sessionId)
    }
    private var foreground = false

    /** `running` snapshot taken when the app backgrounded: background
     *  polls do not drain events, so a turn finishing in the
     *  background still reads running locally on foreground. */
    private var runningAtBackground = false

    /** Latest-wins fence for permission-mode pushes: a stale
     *  `policy.set` completion must not overwrite a newer selection. */
    private var permissionModeGeneration = 0L

    /** Serializes permission-mode pushes (runtime `policy.set` +
     *  `config.patch`): a stale selection must never touch the
     *  engine or config.toml after a newer one was requested. */
    private val permissionModeMutex = Mutex()
    private val pollWake = Channel<Unit>(Channel.CONFLATED)
    private var activeTurnStarted = false
    private var lastReplayedSessionId: String? = null
    private var lastReplayedSeq: Long = -1L

    /** Session owing a resync after a `bridge.overflow` marker arrived while
     *  busy; cleared on successful resync, session change, or disconnect. */
    private var pendingOverflowResyncSessionId: String? = null

    /** First instant the pending overflow mark was recorded; NOT refreshed
     *  by subsequent markers/polls, so the deadline is anchored to the
     *  first observed gap. Null = no mark outstanding. */
    private var pendingOverflowSinceMs: Long? = null
    private var lastLivePollEventMs: Long = 0L
    private var lastOverflowProbeMs: Long = 0L

    /** Mark [sessionId] as owing an overflow resync. The first pending
     *  marker anchors [pendingOverflowSinceMs]; later markers for the same
     *  session leave it untouched. */
    private fun markPendingOverflow(sessionId: String) {
        if (pendingOverflowResyncSessionId != sessionId || pendingOverflowSinceMs == null) {
            pendingOverflowResyncSessionId = sessionId
            pendingOverflowSinceMs = nowMs()
        }
    }

    private fun clearPendingOverflow() {
        pendingOverflowResyncSessionId = null
        pendingOverflowSinceMs = null
    }

    /** turn.prompt/steer/turn.cancel RPCs in flight (main-confined, like
     *  the other VM fields); the stale-running probe must not race them. */
    private var inFlightTurnRpcs = 0
    private val messageSeqById = mutableMapOf<String, Long>()


    init {
        // Route every runtime config.patch result into the pending
        // badge state (badges render only for AtCompaction/
        // NextSession pending keys; Live patches leave them-empty).
        runtime.setConfigReloadListener { result ->
            acceptConfigReloadReport(result)
        }
        viewModelScope.launch {
            runtime.routerStartSettled.collect {
                refreshRouterStatus()
                // The native start settling only proves the HTTP
                // listener is up; the provider catalog snapshot can
                // still lag, so refetch with bounded retries instead
                // of a single shot that wedges the picker empty.
                // While connecting, primeModels owns the retry cadence;
                // a parallel background retry would flicker loading state.
                if (!_state.value.connecting) {
                    routerSession.scheduleModelRefreshRetry()
                }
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
        if (!canNavigateToSessions(_state.value)) return
        _state.update { it.copy(destination = AppDestination.Sessions, sessionsLoading = true) }
        refreshSessions()
    }

    fun closeSessions() {
        _state.update { it.dismissSessionsDestination() }
    }

    fun openProviders() = routerSession.openProviders()

    fun closeProviders() = routerSession.closeProviders()

    fun openDiagnostics() {
        _state.update { it.copy(destination = AppDestination.Diagnostics) }
    }

    fun closeDiagnostics() {
        _state.update { it.dismissDiagnosticsDestination() }
    }

    fun openFiles() {
        _state.update { it.copy(destination = AppDestination.Files) }
    }

    fun closeFiles() {
        _state.update { it.dismissFilesDestination() }
    }

    fun openMcp() {
        if (!canNavigateToMcp(_state.value)) return
        _state.update { it.copy(destination = AppDestination.Mcp) }
        // No fetch here: AgentMcpScreen's composition effect is the
        // single trigger (also covers process-death restore, where
        // openMcp never runs).
    }

    fun closeMcp() {
        _state.update { it.dismissMcpDestination() }
    }

    /** Fetches (or refetches) the MCP server list via the runtime
     *  `mcp.list` seam; a failed/absent result surfaces the generic
     *  MCP error and keeps the last snapshot (never trusts blind). */
    fun refreshMcp() {
        val expectedSessionId = _state.value.sessionId
        val generation = beginMcpRequest(expectedSessionId)
        viewModelScope.launch { refreshMcpInternal(expectedSessionId, generation) }
    }

    /** Claims a fresh request generation and shows the loading state
     *  synchronously, so the caller's immediate UI state is stable even
     *  before its coroutine is dispatched. */
    private fun beginMcpRequest(expectedSessionId: String?): Long {
        val generation = ++mcpRequestGeneration
        _state.update { state ->
            if (state.sessionId != expectedSessionId) {
                state
            } else {
                state.copy(mcpUiState = state.mcpUiState.copy(loading = true, error = null))
            }
        }
        return generation
    }

    /** Single fenced `mcp.list` refresh: claims a fresh request
     *  generation (unless pre-claimed), awaits the runtime call, and
     *  applies the snapshot only when neither the generation nor the
     *  session moved. */
    private suspend fun refreshMcpInternal(
        expectedSessionId: String?,
        generation: Long = beginMcpRequest(expectedSessionId),
    ) {
        fetchMcpListAndApply(expectedSessionId, generation)
    }

    private suspend fun fetchMcpListAndApply(expectedSessionId: String?, generation: Long) {
        val result = runCatching { runtime.mcpList() }
            .onFailure { failure ->
                if (failure is CancellationException) throw failure
                DiagLog.w(
                    "viewmodel",
                    "mcp_list_failed",
                    "mcp.list failed: ${failure.message}",
                    mapOf("err" to failure.javaClass.simpleName),
                    failure,
                )
            }
            .getOrNull()
        if (!mcpResponseApplies(generation, mcpRequestGeneration, expectedSessionId, _state.value.sessionId)) {
            return
        }
        val decoded = decodeMcpListResult(result)
        val genericError = resources.getString(R.string.mcp_error_generic)
        _state.update { state ->
            if (!mcpResponseApplies(generation, mcpRequestGeneration, expectedSessionId, state.sessionId)) {
                state
            } else {
                state.copy(mcpUiState = mcpUiStateAfterList(state.mcpUiState, decoded, genericError))
            }
        }
    }

    /** Refreshes one server globally (`server == null` → `mcp.refresh`
     *  with `{}`) or per server (`{"server": id}`): calls the runtime
     *  `mcp.refresh` seam, then refetches `mcp.list`. A failed refresh
     *  still refetches (the list is authoritative); the failure only
     *  surfaces when the list itself cannot be loaded. */
    fun refreshMcpServer(server: String?) {
        val id = server?.trim()?.takeIf { it.isNotEmpty() }
        if (id != null && id in _state.value.mcpUiState.busyServerIds) return
        if (id != null) markMcpBusy(id)
        val expectedSessionId = _state.value.sessionId
        val generation = beginMcpRequest(expectedSessionId)
        viewModelScope.launch {
            try {
                val refreshed = runCatching { runtime.refreshMcp(id) }
                    .onFailure { failure ->
                        if (failure is CancellationException) throw failure
                        DiagLog.w(
                            "viewmodel",
                            "mcp_refresh_failed",
                            "mcp.refresh failed: ${failure.message}",
                            mapOf("err" to failure.javaClass.simpleName),
                            failure,
                        )
                    }
                    .getOrDefault(false)
                if (!refreshed) {
                    DiagLog.w("viewmodel", "mcp_refresh_failed", "mcp.refresh not acknowledged")
                }
                if (generation != mcpRequestGeneration) return@launch
                fetchMcpListAndApply(expectedSessionId, generation)
            } finally {
                if (id != null) clearMcpBusy(id, expectedSessionId)
            }
        }
    }

    /** Toggles one MCP server via `mcp.set_enabled`; on success the
     *  list refetches (awaited) so status/tools reflect the engine
     *  snapshot before the busy fence clears. */
    fun setMcpEnabled(server: String, enabled: Boolean) {
        val id = server.trim()
        if (id.isEmpty()) return
        if (id in _state.value.mcpUiState.busyServerIds) return
        markMcpBusy(id)
        val expectedSessionId = _state.value.sessionId
        viewModelScope.launch {
            try {
                val applied = runCatching { runtime.setMcpEnabled(id, enabled) }
                    .onFailure { failure ->
                        if (failure is CancellationException) throw failure
                        DiagLog.w(
                            "viewmodel",
                            "mcp_set_enabled_failed",
                            "mcp.set_enabled failed: ${failure.message}",
                            mapOf("err" to failure.javaClass.simpleName),
                            failure,
                        )
                    }
                    .getOrDefault(false)
                if (applied) {
                    refreshMcpInternal(expectedSessionId)
                } else if (_state.value.sessionId == expectedSessionId) {
                    _state.update { state ->
                        state.copy(
                            mcpUiState = state.mcpUiState.copy(
                                error = resources.getString(R.string.mcp_error_generic),
                            ),
                        )
                    }
                }
            } finally {
                clearMcpBusy(id, expectedSessionId)
            }
        }
    }

    /** Trusts one MCP server at the exact [expectedHash] shown for
     *  it; a blank/missing hash never sends `mcp.trust` (no trusting
     *  without the expected hash, never on a network error). On
     *  success the list refetches (awaited) before the busy fence
     *  clears. */
    fun trustMcp(server: String, expectedHash: String?) {
        val id = server.trim()
        val hash = expectedHash?.trim()?.takeIf { it.isNotEmpty() }
        if (id.isEmpty() || hash == null || id in _state.value.mcpUiState.busyServerIds) return
        // Exact-hash fence against the live snapshot: a missing
        // server or a stale hash (changed since render) returns
        // silently without sending `mcp.trust`.
        if (!canTrustMcpIn(_state.value.mcpUiState, id, hash)) return
        markMcpBusy(id)
        val expectedSessionId = _state.value.sessionId
        viewModelScope.launch {
            try {
                val applied = runCatching { runtime.trustMcp(id, hash) }
                    .onFailure { failure ->
                        if (failure is CancellationException) throw failure
                        DiagLog.w(
                            "viewmodel",
                            "mcp_trust_failed",
                            "mcp.trust failed: ${failure.message}",
                            mapOf("err" to failure.javaClass.simpleName),
                            failure,
                        )
                    }
                    .getOrDefault(false)
                if (applied) {
                    refreshMcpInternal(expectedSessionId)
                } else if (_state.value.sessionId == expectedSessionId) {
                    _state.update { state ->
                        state.copy(
                            mcpUiState = state.mcpUiState.copy(
                                error = resources.getString(R.string.mcp_error_generic),
                            ),
                        )
                    }
                }
            } finally {
                clearMcpBusy(id, expectedSessionId)
            }
        }
    }

    private fun markMcpBusy(serverId: String) {
        _state.update { state ->
            state.copy(mcpUiState = state.mcpUiState.copy(busyServerIds = state.mcpUiState.busyServerIds + serverId))
        }
    }

    private fun clearMcpBusy(serverId: String, expectedSessionId: String?) {
        _state.update { state ->
            if (state.sessionId != expectedSessionId) {
                state
            } else {
                state.copy(
                    mcpUiState = state.mcpUiState.copy(busyServerIds = state.mcpUiState.busyServerIds - serverId),
                )
            }
        }
    }

    fun workspaceDirectory(): java.io.File? = runtime.workspaceDir()

    /**
     * Restores a persisted destination (process death) from the screen's
     * rememberSaveable sync. No-op for Chat, and whenever the VM already
     * holds a non-default destination (rotation keeps the VM, so this
     * must not clobber the live destination). Sessions refetches once
     * connected; while still connecting the fetch defers until then.
     */
    fun restoreDestination(destination: AppDestination) {
        if (destination == AppDestination.Chat) return
        if (_state.value.destination != AppDestination.Chat) return
        if (_state.value.connecting) {
            // Startup connect auto-opens the last session and dismisses
            // the Sessions destination; restore after it settles instead
            // so the persisted destination survives process death.
            viewModelScope.launch {
                _state.first { !it.connecting }
                if (_state.value.destination == AppDestination.Chat) {
                    restoreDestination(destination)
                }
            }
            return
        }
        val shouldFetchSessions = destination == AppDestination.Sessions
        _state.update {
            it.copy(destination = destination, sessionsLoading = shouldFetchSessions)
        }
        if (shouldFetchSessions) {
            refreshSessions()
        }
    }

    suspend fun providerManagementSecret(): String = routerSession.providerManagementSecret()

    fun saveOpenCodeKey(value: String) = routerSession.saveOpenCodeKey(value)

    fun clearOpenCodeKey() = routerSession.clearOpenCodeKey()

    fun refreshRouterStatus() = routerSession.refreshRouterStatus()

    fun startRouter() = routerSession.startRouter()

    fun stopRouter() = routerSession.stopRouter()

    fun dismissRouterError() = routerSession.dismissRouterError()

    fun refreshSessions() {
        if (_state.value.connecting) return
        viewModelScope.launch { fetchSessions() }
    }

    fun refreshModels() = routerSession.refreshModels()

    fun setForeground(active: Boolean) {
        val wasForeground = foreground
        foreground = active
        if (active && !wasForeground) {
            pollWake.trySend(Unit)
            val wasRunningAtBackground = runningAtBackground
            runningAtBackground = false
            // A pending bridge-overflow mark proves events were
            // missed while backgrounded, so idle+synced cannot be
            // claimed (see AskCoordinator.recoverGatesOnForeground).
            val localSynced = pendingOverflowResyncSessionId == null
            // Backgrounding cleared the local Approval/Ask gates;
            // recover any gate the engine still holds before the
            // next poll tick would (ATT-33).
            viewModelScope.launch {
                askCoordinator.recoverGatesOnForeground(
                    wasRunningAtBackground = wasRunningAtBackground,
                    localSynced = localSynced,
                ) {
                    val snapshot = _state.value
                    val sid = snapshot.sessionId
                    if (sid != null && !snapshot.sessionBusy) {
                        resyncSessionFromPoll(sid, "foreground gate recovery")
                    }
                }
            }
        } else if (!active) {
            runningAtBackground = _state.value.running
            askCoordinator.invalidateAsk()
            _state.update {
                it.copy(
                    approval = null,
                    pendingApprovals = emptyList(),
                    approvalReceipt = null,
                    approvalSubmitting = false,
                    ask = null,
                    pendingAsks = emptyList(),
                    askSubmitting = false,
                )
            }
        }
        viewModelScope.launch { runtime.setForeground(active) }
    }

    fun disconnect() {
        saveCurrentDraft()
        pendingPartialArgs.clear()
        clearPendingOverflow()
        activeTurnStarted = false
        discardPendingVisualDeltas()
        currentAssistantMessageId = null
        resetReplayWatermark()
        // An in-flight ask response must not resurrect the prompt into
        // the disconnected state after an explicit disconnect (review).
        askCoordinator.invalidateAsk()
        mcpRequestGeneration++
        _state.update {
            it.copy(
                running = false,
                connected = false,
                connecting = false,
                userStopped = true,
                mcpUiState = McpUiState(),
                cancelling = false,
                retryWait = null,
                approval = null,
                pendingApprovals = emptyList(),
                approvalReceipt = null,
                approvalSubmitting = false,
                ask = null,
                pendingAsks = emptyList(),
                askSubmitting = false,
                sessionInfo = it.sessionInfo.copy(
                    lastSeq = -1L,
                    interruptedCalls = 0,
                    interruptedTurns = 0,
                ),
                timeline = finishStreaming(settleRunningTools(it.timeline)),
            )
        }
        pollJob?.cancel()
        pollJob = null
        routerSession.invalidate()
        runtimeScope.launch(NonCancellable) { runtime.close() }
    }

    override fun onCleared() {
        activeTurnStarted = false
        clearPendingOverflow()
        discardPendingVisualDeltas()
        currentAssistantMessageId = null
        resetReplayWatermark()
        _state.update {
            it.copy(
                running = false,
                cancelling = false,
                retryWait = null,
                sessionInfo = UiSessionInfo(),
            )
        }

        pollJob?.cancel()
        pollJob = null
        routerSession.invalidate()

        runtimeScope.cancel()
        super.onCleared()
    }

    fun updateInput(text: String) {
        _state.update { it.copy(input = text) }
        refreshFileSuggestions(text)
    }

    private val fileIndex = WorkspaceFileIndex()
    private var fileSuggestionJob: Job? = null

    /** Recomputes `@` suggestions for the trailing token of [text]
     *  off the main thread; clears them when no token is present. */
    private fun refreshFileSuggestions(text: String) {
        val token = atToken(text)
        if (token == null) {
            if (_state.value.fileSuggestions.isNotEmpty()) {
                _state.update { it.copy(fileSuggestions = emptyList()) }
            }
            return
        }
        val root = _state.value.sessionInfo.workspace
        if (root.isBlank()) return
        fileSuggestionJob?.cancel()
        fileSuggestionJob = viewModelScope.launch {
            val suggestions = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                fileIndex.suggestions(root, token.second)
            }
            // Drop stale results when the draft or workspace moved on.
            if (atToken(_state.value.input) == token &&
                _state.value.sessionInfo.workspace == root
            ) {
                _state.update { it.copy(fileSuggestions = suggestions) }
            }
        }
    }

    /** Streaming entry point for one picked attachment: sniffs the
     *  content kind from the first bytes, validates UTF-8 for text on
     *  the fly, and stages via the runtime so peak RAM stays bounded
     *  by the inline threshold regardless of source size. [openStream]
     *  is invoked on IO and must return a fresh stream (or null). */
    @Suppress("LongMethod", "CyclomaticComplexMethod", "LongParameterList", "TooGenericExceptionCaught")
    suspend fun addPickedAttachmentStream(
        meta: PickedMeta,
        canAcceptImages: Boolean,
        openStream: () -> InputStream?,
    ) {
        val result = try {
            runCatching {
                withContext(Dispatchers.IO) {
                    val input = openStream() ?: return@withContext "could not read the selected attachment"
                    input.use { stream ->
                val sniffBuffer = ByteArray(SNIFF_HEAD_BYTES)
                var sniffed = 0
                while (sniffed < sniffBuffer.size) {
                    val read = stream.read(sniffBuffer, sniffed, sniffBuffer.size - sniffed)
                    if (read < 0) break
                    sniffed += read
                }
                val magic = sniffBuffer.copyOf(minOf(sniffed, SNIFF_MAGIC_BYTES))
                var kind = sniffPickedKind(magic, meta.mime)
                val head = sniffBuffer.copyOf(sniffed)
                if (kind == PickedKind.BINARY && sniffed > 0 && isTextLikeBytes(head, allowTruncatedTail = true)) {
                    kind = if (meta.name.lowercase().endsWith(".json")) {
                        PickedKind.JSON
                    } else {
                        PickedKind.TEXT
                    }
                }
                val stagedCap = AttachmentLimitState.maxStagedAttachmentBytes
                val maxBytes = maxOf(AttachmentLimitState.maxAttachmentBytes, stagedCap)
                val mime = pickedMimeFor(kind)
                val isImage = kind == PickedKind.IMAGE_PNG || kind == PickedKind.IMAGE_JPEG ||
                    kind == PickedKind.IMAGE_WEBP || kind == PickedKind.IMAGE_GIF
                if (kind == PickedKind.BINARY) {
                    return@withContext "unsupported attachment: unrecognized binary content"
                }
                if (isImage && !canAcceptImages) {
                    return@withContext "the current model does not accept images"
                }
                if (!isImage && kind != PickedKind.TEXT && kind != PickedKind.JSON) {
                    return@withContext "unsupported attachment type"
                }
                val combined = object : java.io.InputStream() {
                    private var headPos = 0
                    @Suppress("MagicNumber")
                    override fun read(): Int =
                        if (headPos < head.size) head[headPos++].toInt() and UTF8_MASK else stream.read()
                    @Suppress("ReturnCount")
                    override fun read(b: ByteArray, off: Int, len: Int): Int {
                        if (len == 0) return 0
                        if (headPos < head.size) {
                            val n = minOf(len, head.size - headPos)
                            System.arraycopy(head, headPos, b, off, n)
                            headPos += n
                            return n
                        }
                        return stream.read(b, off, len)
                    }
                    override fun close() = stream.close()
                }
                val attachmentKind = if (isImage) "image" else "file"
                val noun = if (isImage) "image" else "file"
                when (val streamed = runtime.stageAttachmentStream(
                    combined,
                    STAGED_ATTACHMENT_THRESHOLD_BYTES,
                    maxBytes,
                )) {
                    null -> "could not read the selected $noun (too large or unreadable)"
                    is StreamedAttachment.Inline -> {
                        val bytes = streamed.bytes
                        if (!isImage && !isTextLikeBytes(bytes)) {
                            "selected file is not valid UTF-8 text"
                        } else {
                            stagePendingAttachment(
                                kind = attachmentKind,
                                noun = noun,
                                mimeError = { null },
                                name = meta.name,
                                mime = mime,
                                bytes = bytes,
                            )
                            null
                        }
                    }
                    is StreamedAttachment.Staged -> {
                        if (!isImage && !validateStagedTextFile(streamed.name)) {
                            runtime.deleteStagedAttachment(streamed.name)
                            "selected file is not valid UTF-8 text"
                        } else {
                            registerStagedAttachment(
                                kind = attachmentKind,
                                noun = noun,
                                name = meta.name,
                                mime = mime,
                                stagedName = streamed.name,
                                size = streamed.size,
                            )
                            null
                        }
                    }
                }
                    }
                }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            Result.failure(t)
        }
        val failure = result.exceptionOrNull()
        if (failure is CancellationException) throw failure
        val errorText = failure?.let {
            "could not read the selected attachment"
        } ?: result.getOrNull()
        if (errorText != null) {
            _state.update { it.copy(error = errorText) }
        }
    }

    @Suppress("ReturnCount")
    private fun validateStagedTextFile(name: String): Boolean {
        val dir = runtime.stagingDir() ?: return false
        val file = File(dir, name)
        if (!file.isFile) return false
        return try {
            file.inputStream().use { isValidUtf8TextStream(it) }
        } catch (_: java.io.IOException) {
            false
        }
    }

    @Suppress("LongParameterList")
    private fun registerStagedAttachment(
        kind: String,
        noun: String,
        name: String,
        mime: String,
        stagedName: String,
        size: Long,
    ) {
        val stagedCap = AttachmentLimitState.maxStagedAttachmentBytes
        val error = when {
            size <= 0L -> "selected $noun is empty"
            size > stagedCap -> "$noun is ${size / 1024} KiB; the limit is ${stagedCap / 1024} KiB per attachment"
            _state.value.pendingAttachments.size >= AttachmentLimitState.maxAttachments ->
                "at most ${AttachmentLimitState.maxAttachments} attachments per message"
            else -> null
        }
        if (error != null) {
            runtime.deleteStagedAttachment(stagedName)
            _state.update { it.copy(error = error) }
            return
        }
        val attachment = UiAttachment(
            kind = kind,
            mime = mime,
            name = name.trim().take(AttachmentLimitState.maxAttachmentNameChars),
            dataBase64 = "",
            stagedPath = stagedName,
        )
        // Pure CAS transform; registration is derived from the
        // committed state (the pre-check above already handled the
        // error surfacing, this only re-guards the cap race).
        val updated = _state.updateAndGet { state ->
            if (state.pendingAttachments.size >= AttachmentLimitState.maxAttachments) {
                state.copy(
                    error = "at most ${AttachmentLimitState.maxAttachments} attachments per message",
                )
            } else {
                state.copy(
                    pendingAttachments = state.pendingAttachments + attachment,
                    error = null,
                )
            }
        }
        if (updated.pendingAttachments.none { it.stagedPath == stagedName }) {
            runtime.deleteStagedAttachment(stagedName)
        }
    }

    /** Stage one picked image (bytes already read by the caller on IO).
     *  Rejections surface as a clear VM error and stage nothing. */
    suspend fun addPendingAttachment(name: String, mime: String, bytes: ByteArray) {
        stagePendingAttachment(
            kind = "image",
            noun = "image",
            mimeError = {
                if (mime.trim().lowercase() in SUPPORTED_IMAGE_MIMES) {
                    null
                } else {
                    "unsupported image type '$mime': use PNG, JPEG, WebP or GIF"
                }
            },
            name = name,
            mime = mime,
            bytes = bytes,
        )
    }

    /** Stage one picked text document (bytes already read by the caller
     *  on IO); mirrors [addPendingAttachment] with `kind = "file"`. */
    suspend fun addPendingFile(name: String, mime: String, bytes: ByteArray) {
        stagePendingAttachment(
            kind = "file",
            noun = "file",
            mimeError = { cleanMime ->
                if (cleanMime.startsWith("text/") || cleanMime == "application/json") {
                    null
                } else {
                    "unsupported file type '$mime': use text/* or application/json"
                }
            },
            name = name,
            mime = mime,
            bytes = bytes,
        )
    }

    private fun isValidUtf8(bytes: ByteArray): Boolean = try {
        StandardCharsets.UTF_8.newDecoder()
            .onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT)
            .decode(ByteBuffer.wrap(bytes))
        true
    } catch (_: CharacterCodingException) {
        false
    }

    /** CAS-register [attachment] unless the message cap is full;
     *  returns the committed state so callers derive staged-file
     *  cleanup from committed state, not transform side effects. */
    private fun registerPendingAttachment(attachment: UiAttachment): AgentChatUiState =
        _state.updateAndGet { state ->
            if (state.pendingAttachments.size >= AttachmentLimitState.maxAttachments) {
                state.copy(
                    error = "at most ${AttachmentLimitState.maxAttachments} attachments per message",
                )
            } else {
                state.copy(
                    pendingAttachments = state.pendingAttachments + attachment,
                    error = null,
                )
            }
        }

    private suspend fun stagePendingAttachment(
        kind: String,
        noun: String,
        mimeError: (cleanMime: String) -> String?,
        name: String,
        mime: String,
        bytes: ByteArray,
    ) {
        val cleanMime = mime.trim().lowercase()
        val staged = bytes.size > STAGED_ATTACHMENT_THRESHOLD_BYTES
        val capBytes = if (staged) {
            AttachmentLimitState.maxStagedAttachmentBytes
        } else {
            AttachmentLimitState.maxAttachmentBytes
        }
        val mimeRejection = mimeError(cleanMime)
        val error = when {
            mimeRejection != null -> mimeRejection
            kind == "file" && !isValidUtf8(bytes) -> "selected file is not valid UTF-8 text"
            bytes.isEmpty() -> "selected $noun is empty"
            bytes.size > capBytes ->
                "$noun is ${bytes.size / 1024} KiB; the limit is ${capBytes / 1024} KiB per attachment"
            _state.value.pendingAttachments.size >= AttachmentLimitState.maxAttachments ->
                "at most ${AttachmentLimitState.maxAttachments} attachments per message"
            else -> null
        }
        if (error != null) {
            _state.update { it.copy(error = error) }
            return
        }
        val stagedPath = if (staged) {
            runtime.stageAttachment(bytes)
        } else {
            null
        }
        if (staged && stagedPath == null) {
            _state.update { it.copy(error = "could not stage attachment file") }
            return
        }
        val dataBase64 = if (staged) {
            ""
        } else {
            withContext(Dispatchers.Default) {
                Base64.encodeToString(bytes, Base64.NO_WRAP)
            }
        }
        val attachment = UiAttachment(
            kind = kind,
            mime = cleanMime,
            name = name.trim().take(AttachmentLimitState.maxAttachmentNameChars),
            dataBase64 = dataBase64,
            stagedPath = stagedPath.orEmpty(),
        )
        val updated = registerPendingAttachment(attachment)
        if (stagedPath != null && updated.pendingAttachments.none { it.stagedPath == stagedPath }) {
            runtime.deleteStagedAttachment(stagedPath)
        }
    }

    fun removePendingAttachment(index: Int) {
        _state.value.pendingAttachments.getOrNull(index)
            ?.stagedPath
            ?.takeIf { it.isNotBlank() }
            ?.let(runtime::deleteStagedAttachment)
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

    /** Manual `session.compact` on the active idle session. Single-flight:
     *  [canRequestManualCompaction] rejects concurrent taps, mid-turn calls
     *  and corrupt/unconnected sessions before any RPC is sent (the engine
     *  rejects turn-in-progress compactions too). Success feedback comes
     *  from the durable `session.compacted` event's token counts. */
    fun compactContext() {
        val snapshot = _state.value
        if (!canRequestManualCompaction(snapshot)) return
        val sessionId = snapshot.sessionId ?: return
        _state.update { it.copy(compactionInFlight = true, compactionFeedback = null) }
        viewModelScope.launch {
            var compacted = false
            try {
                val response = sendRequest(
                    "session.compact",
                    Json.encodeToJsonElement(
                        SessionCompactParams(sessionId = sessionId, model = snapshot.model.trim()),
                    ).jsonObject,
                )
                if (response.boolOrNull("ok") != true) {
                    _state.update { state ->
                        if (state.sessionId == sessionId) {
                            state.copy(error = responseError(response))
                        } else {
                            state
                        }
                    }
                } else if (response.resultOrNull<SessionCompactResult>()?.compacted != true) {
                    // Engine accepted the request but journaled nothing
                    // (nothing to cut / summarizer produced no summary):
                    // surface it instead of leaving the banner silently.
                    _state.update { state ->
                        if (state.sessionId == sessionId) {
                            state.copy(
                                error = resources.getString(
                                    dev.aragent.agent.R.string.compaction_not_applied,
                                ),
                            )
                        } else {
                            state
                        }
                    }
                } else {
                    compacted = true
                }
            } finally {
                // On success the flight stays held until the durable
                // session.compacted event is applied (it arrives on the
                // poll cadence after this reply); the event handler
                // clears it. A dropped event is covered by the
                // bridge-overflow resync reopening the session.
                if (!compacted) {
                    _state.update { state ->
                        if (state.sessionId == sessionId) {
                            state.copy(compactionInFlight = false)
                        } else {
                            state
                        }
                    }
                }
            }
        }
    }

    /** Dismiss the compaction success banner. */
    fun dismissCompactionFeedback() {
        _state.update { it.copy(compactionFeedback = null) }
    }

    /** Dismisses the visible hook-warning surface (warnings + the
     *  pending-next-session badge) until the next applied status. */
    fun dismissHookWarnings() {
        _state.update { state ->
            if (state.hookWarnings.isEmpty() && !state.hookPendingNextSession) {
                state
            } else {
                state.copy(hookWarnings = emptyList(), hookPendingNextSession = false)
            }
        }
    }

    /** Enables/disables project hooks for the active session via the
     *  runtime `hooks.set_enabled` RPC (`session_id` + `enabled`
     *  params); on success the hook-warning surface clears. */
    fun setHooksEnabled(enabled: Boolean) {
        val sessionId = _state.value.sessionId?.takeIf { it.isNotBlank() } ?: return
        viewModelScope.launch {
            val applied = try {
                runtime.setHooksEnabled(sessionId, enabled)
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                DiagLog.w(
                    "viewmodel",
                    "hooks_set_enabled_failed",
                    "hooks.set_enabled failed: ${failure.message}",
                    mapOf("err" to failure.javaClass.simpleName),
                    failure,
                )
                false
            }
            if (applied) {
                if (_state.value.sessionId == sessionId) {
                    dismissHookWarnings()
                }
            } else {
                _state.update { state ->
                    hookActionErrorState(
                        state,
                        sessionId,
                        resources.getString(R.string.chat_hooks_toggle_failed),
                    )
                }
            }
        }
    }

    /** Confirms trust for the project-hooks snapshot the session
     *  displayed via the runtime `hooks.trust` RPC, then reopens the
     *  session so trusted project hooks compose into a fresh pipeline
     *  (an open actor keeps its snapshot lifetime). While a turn is
     *  running the banner stays visible (the live actor still holds
     *  the untrusted snapshot); hooks apply on the next session open. */
    private suspend fun applyHookTrust(sessionId: String): Boolean {
        if (sessionId.isBlank()) return false
        return try {
            runtime.trustProjectHooks(sessionId)
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            DiagLog.w(
                "viewmodel",
                "hooks_trust_failed",
                "hooks.trust failed: ${failure.message}",
                mapOf("err" to failure.javaClass.simpleName),
                failure,
            )
            false
        }
    }

    fun confirmHookTrust() {
        val sessionId = _state.value.sessionId ?: return
        viewModelScope.launch {
            val applied = applyHookTrust(sessionId)
            if (!applied) {
                _state.update { state ->
                    hookActionErrorState(
                        state,
                        sessionId,
                        resources.getString(R.string.chat_hooks_trust_failed),
                    )
                }
                return@launch
            }
            if (_state.value.sessionId != sessionId) return@launch
            val snapshot = _state.value
            if (!hookTrustReopenEligible(snapshot, inFlightTurnRpcs)) return@launch
            val busy = acquireSessionBusy()
            try {
                openSessionInternal(sessionId)
                // The reopened actor now composes the trusted snapshot;
                // only now is the stale untrusted banner cleared. A
                // failed reopen (ok:false / empty snapshot) returns
                // normally with state.error set — keep the banner.
                val current = _state.value
                if (hookTrustReopenClearedBanner(current, sessionId)) {
                    dismissHookWarnings()
                }
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                DiagLog.w(
                    "viewmodel",
                    "hook_trust_reopen_failed",
                    "hooks.trust: session reopen failed: ${failure.message}",
                    mapOf("err" to failure.javaClass.simpleName),
                    failure,
                )
            } finally {
                releaseSessionBusy(busy)
            }
        }
    }

    fun selectModel(model: String) {
        val selected = model.trim()
        if (selected.isEmpty()) return
        _state.update { state -> withSelectedModel(state, selected) }
        // Persist the reset so a mismatched custom level never
        // resurrects on the next cold start.
        val resolved = _state.value.customThinkingLevel
        viewModelScope.launch { runtime.setCustomThinkingLevel(resolved) }
    }

    private fun currentModelOption(snapshot: AgentChatUiState): ChatModelOption? =
        snapshot.modelOptions.firstOrNull { option ->
            option.modelId == snapshot.model ||
                option.label == snapshot.model ||
                "${option.provider}/${option.modelId}" == snapshot.model
        }

    private fun currentModelLevels(snapshot: AgentChatUiState): List<String> =
        currentModelOption(snapshot)?.effectiveThinkingLevels().orEmpty()

    /**
     * Resolves a persisted custom level against a model's ladder:
     * kept verbatim while declared (or while the model declares no
     * ladder), reset to `high` when the ladder offers it, else to
     * null (provider default) — never forwarded blindly.
     */
    private fun resolveCustomThinkingLevel(custom: String?, levels: List<String>): String? {
        val value = normalizeCustomThinkingLevel(custom)
        return when {
            value == null -> null
            value in levels || levels.isEmpty() -> value
            "high" in levels -> "high"
            else -> null
        }
    }

    fun selectThinkingLevel(level: String?) {
        val requested = level?.trim()?.takeIf { it.isNotEmpty() }
        val levels = currentModelLevels(_state.value)
        // Blank/cleared input resets the custom slot. Invalid
        // (over-long / control-char) input also resets instead of
        // persisting a value the engine would reject on every send.
        // Selecting a declared level clears the stale custom slot.
        val cleared = when {
            requested == null -> null
            normalizeCustomThinkingLevel(requested) == null -> null
            requested in levels -> null
            else -> requested
        }
        if (cleared == null && requested != null &&
            normalizeCustomThinkingLevel(requested) == null
        ) {
            _state.update { state ->
                state.copy(
                    thinkingLevel = resolveCurrentThinkingLevel(
                        state.thinkingLevel,
                        null,
                        levels,
                    ),
                    customThinkingLevel = null,
                )
            }
            viewModelScope.launch { runtime.setCustomThinkingLevel(null) }
            return
        }
        if (requested == null) {
            _state.update { state ->
                state.copy(
                    thinkingLevel = if ("high" in levels) "high" else levels.firstOrNull(),
                    customThinkingLevel = null,
                )
            }
            viewModelScope.launch { runtime.setCustomThinkingLevel(null) }
            return
        }
        _state.update { state ->
            state.copy(
                thinkingLevel = requested,
                customThinkingLevel = cleared,
            )
        }
        if (requested in levels) {
            viewModelScope.launch { runtime.setCustomThinkingLevel(null) }
        } else {
            viewModelScope.launch { runtime.setCustomThinkingLevel(cleared) }
        }
    }

    /**
     * Applies a permission mode only after the engine acknowledges
     * `policy.set`: state and persistence stay on the previous mode
     * when the push fails, and the failure surfaces as `error`.
     * Pushes are serialized latest-wins via [permissionModeGeneration]
     * (a stale completion never overwrites a newer selection), and
     * unknown mode strings fail closed with an error — never widened
     * to `yolo` (the runtime additionally maps unknowns to `prompt`).
     */
    fun selectPermissionMode(mode: String) {
        val requested = mode.trim()
        if (requested !in AgentPreferences.PERMISSION_MODES) {
            _state.update {
                it.copy(error = "unknown permission mode '$mode'")
            }
            return
        }
        val generation = ++permissionModeGeneration
        viewModelScope.launch {
            permissionModeMutex.withLock {
                // Serialized: a superseded selection never reaches the
                // runtime (policy.set + config.patch) at all.
                if (generation != permissionModeGeneration) return@withLock
                val previous = _state.value.permissionMode
                val applied = runtime.setPermissionMode(requested)
                if (generation != permissionModeGeneration) return@withLock
                if (applied) {
                    _state.update { it.copy(permissionMode = requested) }
                } else {
                    _state.update {
                        it.copy(
                            permissionMode = previous,
                            error = "permission mode '$requested' was not applied by the engine",
                        )
                    }
                }
            }
        }
    }

    /**
     * Consumes a host `config.patch` result (or a bare
     * `ConfigReloadReport`) and updates the transient pending-apply
     * badges. Only `AtCompaction` and `NextSession` keys render badges;
     * `OnModelSwitch` keys apply immediately on model switch and are
     * ignored. State lives in memory only and clears on its boundary.
     */
    fun acceptConfigReloadReport(result: JsonObject?) {
        _state.update { state ->
            // Anchor = last completed turn (timeline holds
            // ChatTimelineItems, not TimelineRows; summaries carry ids).
            val anchorTurnId = state.turnSummaries.lastOrNull()?.turnId
            val pending = mergeConfigPendingBadges(state.configPending, result, anchorTurnId)
            if (pending == state.configPending) state else state.copy(configPending = pending)
        }
    }

    /** Loads persisted permission mode + custom thinking level and
     *  re-applies the mode to the engine (cold start). */
    private suspend fun restorePermissionAndThinkingPreferences() {
        val mode = runtime.permissionMode()
        _state.update {
            it.copy(
                permissionMode = mode,
                customThinkingLevel = runtime.customThinkingLevel(),
            )
        }
        // Cold-start re-apply: a failed push keeps the persisted
        // mode for the next connect instead of silently diverging.
        // Display fallbacks (RPC failure / invalid config value)
        // are never pushed back over config.toml.
        if (runtime.permissionModeConfigKnown()) {
            permissionModeMutex.withLock { runtime.setPermissionMode(mode) }
        }
        // One-time migration of the legacy prefs mode into
        // config.toml (source of truth since AppConfig); no-op
        // when already migrated or rejected.
        runtime.migrateLegacyPermissionMode()
    }

    /** Thinking level to send now: the selection when it belongs to
     *  the current model's ladder, else the ladder's first entry.
     *  Custom levels are re-resolved against the current ladder on
     *  every send: kept while declared (or undeclared), reset on
     *  mismatch — never forwarded blindly. */
	private fun effectiveThinkingLevel(snapshot: AgentChatUiState): String? {
		val option = currentModelOption(snapshot)
		val levels = option?.effectiveThinkingLevels().orEmpty()
		val selected = snapshot.thinkingLevel?.trim()?.takeIf { it.isNotEmpty() }
		// Explicit reasoning=false models never receive a thinking level
		// (including custom levels); null reasoning stays unknown and
		// keeps the existing send path.
		return when {
			option?.reasoning == false -> null
			selected != null && selected !in levels ->
				resolveCustomThinkingLevel(selected, levels)
			else ->
				resolveCurrentThinkingLevel(
					snapshot.thinkingLevel,
					snapshot.customThinkingLevel,
					levels,
				)
		}
	}

    /** Acquires one owner token on the session-busy fence; release the
     *  same token in finally. */
    private fun acquireSessionBusy(clearDrillStack: Boolean = false): Long {
        val token = sessionBusyOwners.acquire()
        _state.update {
            it.copy(
                sessionBusy = true,
                drillStack = if (clearDrillStack) emptyList() else it.drillStack,
            )
        }
        return token
    }

    private fun releaseSessionBusy(token: Long) {
        if (sessionBusyOwners.release(token)) {
            _state.update { it.copy(sessionBusy = false) }
        }
    }

    fun newSession() {
        val snapshot = _state.value
        if (snapshot.running || snapshot.connecting || snapshot.sessionBusy) return
        val busy = acquireSessionBusy(clearDrillStack = true)
        viewModelScope.launch {
            try {
                createSession()
            } finally {
                releaseSessionBusy(busy)
            }
        }
    }

    fun renameSession(sessionId: String, title: String) {
        val trimmed = title.trim()
        if (sessionId.isBlank() || trimmed.isEmpty()) return
        val snapshot = _state.value
        if (snapshot.connecting || snapshot.sessionBusy) return
        val busy = acquireSessionBusy()
        viewModelScope.launch {
            try {
                renameSessionInternal(sessionId, trimmed)
            } finally {
                releaseSessionBusy(busy)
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
        val busy = acquireSessionBusy(clearDrillStack = true)
        viewModelScope.launch {
            try {
                openSessionInternal(id)
            } finally {
                releaseSessionBusy(busy)
            }
        }
    }

    /** Adopt engine limits from `session.open`; bad values ignored. */
    private fun applyEngineAttachmentLimits(limits: JsonElement?) {
        val obj = limits as? JsonObject ?: return
        obj["maxAttachments"]?.jsonPrimitive?.intOrNull
            ?.takeIf { it in 1..16 }
            ?.let { AttachmentLimitState.maxAttachments = it }
        obj["maxAttachmentBytes"]?.jsonPrimitive?.intOrNull
            ?.takeIf { it in 1..(16 * 1024 * 1024) }
            ?.let { AttachmentLimitState.maxAttachmentBytes = it }
        obj["maxAttachmentNameChars"]?.jsonPrimitive?.intOrNull
            ?.takeIf { it in 1..1024 }
            ?.let { AttachmentLimitState.maxAttachmentNameChars = it }
        obj["maxStagedAttachmentBytes"]?.jsonPrimitive?.intOrNull
            ?.takeIf { it in 1..MAX_STAGED_ATTACHMENT_CEILING }
            ?.let { AttachmentLimitState.maxStagedAttachmentBytes = it }
    }

    /** Drill into a persisted subagent child session from its task card.
     *  The parent context is pushed only on successful open; the
     *  engine single-active model closes the parent actor. */
    fun openChildSession(childId: String, roleLabel: String) {
        val snapshot = _state.value
        if (!snapshot.connected || snapshot.sessionBusy) return
        if (snapshot.running) {
            _state.update {
                it.copy(error = resources.getString(R.string.chat_subagent_turn_running))
            }
            return
        }
        val context = drillContext(snapshot.sessionId, childId, roleLabel) ?: return
        val busy = acquireSessionBusy()
        viewModelScope.launch {
            try {
                openSessionInternal(childId)
                if (_state.value.sessionId == childId) {
                    _state.update { current ->
                        if (current.drillStack.lastOrNull()?.childId == context.childId) {
                            current
                        } else {
                            current.copy(drillStack = current.drillStack + context)
                        }
                    }
                }
            } finally {
                releaseSessionBusy(busy)
            }
        }
    }

    /** Pop one drill-in level, reopening the parent session. */
    fun closeDrillIn() {
        val snapshot = _state.value
        if (snapshot.running || snapshot.connecting || snapshot.sessionBusy) return
        val context = snapshot.drillStack.lastOrNull() ?: return
        val busy = acquireSessionBusy()
        viewModelScope.launch {
            try {
                openSessionInternal(context.parentId)
                if (_state.value.sessionId == context.parentId) {
                    _state.update { current ->
                        if (current.drillStack.lastOrNull() == context) {
                            val (remaining, _) = drillStackAfterPop(current.drillStack)
                            current.copy(drillStack = remaining)
                        } else {
                            current
                        }
                    }
                }
            } finally {
                releaseSessionBusy(busy)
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
        val sessionResult = response.resultOrNull<SessionResult>()
        val snapshot = sessionResult?.session
        val header = snapshot?.header?.takeIf { it.sessionId.isNotBlank() }
        if (snapshot == null || header == null) {
            _state.update { it.copy(error = "session.open returned no session") }
            return
        }
        applyEngineAttachmentLimits(sessionResult?.limits)
        val interrupted = snapshot.interruptedCalls
        val interruptedTurns = snapshot.interruptedTurns
        val replay = timelineProjector.mapTimelineItems(
            snapshot.timeline,
            interruptedTurns,
            snapshot.lastSeq,
            snapshot.lastEventTs,
        )
        messageSeqById.clear()
        messageSeqById.putAll(replay.messageSeqById)
        saveCurrentDraft()
        pendingPartialArgs.clear()
        runtime.setLastOpenedSessionId(header.sessionId)
        val restoredModel = snapshot.lastModel?.takeIf { it.isNotBlank() }
        val draftForOpen = savedDraft(header.sessionId)
        activeTurnStarted = false
        discardPendingVisualDeltas()
        currentAssistantMessageId = null
        liveTurnId = ""
        knownToolCalls.clear()
        resetReplayWatermark(header.sessionId, replay.maxSeq)
        // A fresh open (manual switch or overflow resync) reloads the
        // timeline, superseding any pending overflow mark.
        clearPendingOverflow()
        askCoordinator.invalidateAsk()
        mcpRequestGeneration++
        // Same resolution as live events: recompute the percent from
        // used/window when the engine snapshot carries no percent, so
        // a restored session does not stuck-null the status bar.
        val snapshotContext = contextUpdate(snapshot.context)
        // Session stats from the engine carry cross-step cache sums; the
        // UI shows only the latest request's cache read (same rule as the
        // live accumulator and turn footer).
        val restoredLastRequest = replay.timeline.asReversed()
            .filterIsInstance<ChatTimelineItem.Message>()
            .map { it.message }
            .firstOrNull { it.role == "assistant" && (it.tokensIn != null || it.cacheRead != null) }
        _state.update { current ->
            // Restored model goes through the same selection as a
            // picker switch (ladder-resolved thinking level/custom
            // slot) instead of copying the raw id over stale levels.
            val base = if (restoredModel != null) {
                withSelectedModel(current, restoredModel)
            } else {
                current
            }
            base.copy(
                sessionId = header.sessionId,
                mcpUiState = McpUiState(),
                input = draftForOpen.first,
                pendingAttachments = draftForOpen.second,
                configPending = configPendingAfterBoundary(
                    current.configPending,
                    ConfigReloadBoundary.SessionReopen,
                ),
                // Retention budget is applied once inside the load
                // projector (mapTimelineItems); no second pass here.
                timeline = replay.timeline,
                queuedPrompts = emptyList(),
                approval = null,
                pendingApprovals = emptyList(),
                approvalReceipt = null,
                approvalSubmitting = false,
                ask = null,
                pendingAsks = emptyList(),
                askSubmitting = false,
                running = false,
                cancelling = false,
                retryWait = null,
                sessionInfo = UiSessionInfo(
                    workspace = header.workspace,
                    createdAt = header.createdAt,
                    lastSeq = replay.maxSeq,
                    interruptedCalls = interrupted.size,
                    interruptedTurns = interruptedTurns.size,
                    corrupt = snapshot.corrupt,
                ),
                error = null,
                rateLimitRetryAfterMs = null,
                rateLimitDeadlineMs = null,
                contextPercent = snapshotContext?.percent,
                contextUsedTokens = snapshotContext?.usedTokens ?: 0L,
                contextBreakdown = snapshotContext?.breakdown,
                contextWindowTokens = snapshotContext?.window,
                lastAssistantPromptTokens = null,
                lastRequestCacheReadTokens = null,
                compactionFeedback = null,
                compactionInFlight = false,
                hookWarnings = emptyList(),
                hookPendingNextSession = false,
                // Null stats must not wipe live counters;
                // keep the previous stats (folds resume on them).
                sessionStats = snapshot.stats?.let { stats ->
                    UiSessionStats(
                        turns = stats.turns,
                        userMessages = stats.userMessages,
                        assistantMessages = stats.assistantMessages,
                        toolResults = stats.toolResults,
                        toolErrors = stats.toolErrors,
                        toolCalls = stats.toolCalls,
                        tokensIn = stats.tokensIn,
                        tokensOut = stats.tokensOut,
                        cacheReadTokens = restoredLastRequest?.cacheRead,
                        lastRequestTokensIn = restoredLastRequest?.tokensIn,
                        reasoningTokens = stats.reasoningTokens,
                        totalTokens = stats.totalTokens,
                        cost = stats.cost,
                        premiumRequests = stats.premiumRequests,
                        durationMs = stats.durationMs,
                    )
                } ?: if (current.sessionId != id) UiSessionStats() else current.sessionStats,
                turnSummaries = snapshot.turns.map { it.toUiTurnSummary() },
                phase = UiPhase.Ready,
            ).dismissSessionsDestination()
        }
        // session.open carries no hook warnings; sync them from one
        // fire-and-forget status probe (non-blocking: the open itself
        // already landed) so an untrusted hooks.json warns right away
        // instead of waiting for a poll-loop probe. A failed/inconclusive
        // probe leaves the cleared surface as-is.
        viewModelScope.launch { sessionStatusProbe(header.sessionId) }
        fetchSessions()
    }

    fun deleteSession(id: String) {
        val snapshot = _state.value
        if (snapshot.running || snapshot.connecting || snapshot.sessionBusy) return
        val busy = acquireSessionBusy()
        viewModelScope.launch {
            try {
                deleteSessionInternal(id)
            } finally {
                releaseSessionBusy(busy)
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
                discardSessionDraft(id)
            }
            return
        }
        _state.update { current ->
            val stack = current.drillStack.filter { it.parentId != id && it.childId != id }
            if (stack == current.drillStack) current else current.copy(drillStack = stack)
        }
        if (_state.value.sessionId == id) {
            resetActiveSession()
            createSession()
        } else {
            fetchSessions()
        }
        discardSessionDraft(id)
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
        val busy = acquireSessionBusy(clearDrillStack = true)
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
                val newSessionId = response.resultOrNull<SessionResult>()
                    ?.session?.header?.sessionId?.takeIf { it.isNotBlank() }
                if (newSessionId == null) {
                    onFailure()
                    return@launch
                }
                openSessionInternal(newSessionId)
            } finally {
                releaseSessionBusy(busy)
            }
        }
    }

    /**
     * Forks the active session at [message]. The journal seq rides on the
     * model (`ChatMessage.seq`, populated during snapshot timeline restore
     * and on live assistant.message finalization); the side map remains a
     * fallback for messages created without one (turn notices, optimistic
     * user messages whose seq arrives with the `turn.prompt` response).
     * Messages without a known seq fail via [onFailure] instead of forking
     * the whole journal.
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
     * [atSeq] (exclusive), with [mode] selecting which halves rewind:
     * `both` (default) truncates the journal and restores files,
     * `chat_only` truncates the journal only, `files_only` restores files
     * without touching the journal. The engine cancels any running turn
     * first (abort-drop), and journal modes return the rewound text.
     * On success the snapshot is reloaded through the regular open flow
     * (authoritative timeline + replay watermark reset for the reused
     * seqs) and, for journal modes, [fallbackText] — or the
     * engine-returned text — becomes the composer draft. Unlike fork, a
     * running turn does not block: the engine cancels it. [onFailure]
     * runs when the rewind cannot be performed (busy, corrupt, or a
     * backend error).
     */
    fun rewindFromMessage(
        sessionId: String,
        atSeq: Long,
        fallbackText: String,
        mode: RewindMode = RewindMode.Both,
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
        val busy = acquireSessionBusy()
        rewindController.begin(sessionId)
        viewModelScope.launch {
            var rewound = false
            try {
                val response = sendRequest(
                    "session.rewind",
                    Json.encodeToJsonElement(
                        SessionRewindParams(sessionId = sessionId, seq = atSeq, mode = mode),
                    ).jsonObject,
                )
                if (response.boolOrNull("ok") != true) {
                    onFailure()
                    return@launch
                }
                rewound = true
                val text = response.resultOrNull<SessionRewindResult>()?.text
                    ?.takeIf { it.isNotEmpty() }
                    ?: fallbackText
                openSessionInternal(sessionId)
                _state.update { state ->
                    if (state.sessionId == sessionId) {
                        state.copy(
                            input = if (
                                mode != RewindMode.FilesOnly &&
                                    state.input == inputAtStart &&
                                    state.pendingAttachments == attachmentsAtStart
                            ) text else state.input,
                            running = false,
                            cancelling = false,
                            retryWait = null,
                        )
                    } else {
                        state
                    }
                }
            } finally {
                // Success: stale live events from the cancelled turn
                // may still sit in the bridge queue; suppression drops
                // them in applyEvent while set, and drain-until-empty
                // discards the buffered batch before unsuppressing.
                // Failure (the engine rejected before cancelling any
                // active turn): leave the ongoing turn untouched — no
                // snapshot reopen (which would clear `running` and the
                // streaming timeline) and no drain of its events; only
                // unsuppress so the live stream resumes.
                if (rewound) runCatching { rewindController.drain(runtime) }
                rewindController.end(sessionId)
                if (!rewound) resyncAfterRewindFailure(sessionId)
                releaseSessionBusy(busy)
            }
        }
    }

    /** Failed rewind: events dropped while suppressed are unrecoverable
     *  by seq-gap; resync the authoritative snapshot so a still-active
     *  turn resumes visibly (no-op when the session changed). A locally
     *  running turn is NEVER reopened — the engine rejected the rewind
     *  before cancelling it, so its live stream must keep draining.
     *  Idle failures probe `session.status` first so a stale local idle
     *  state cannot clobber an engine-side running turn. */
    private suspend fun resyncAfterRewindFailure(sessionId: String) {
        val current = _state.value
        if (current.sessionId != sessionId || !rewindFailureMayResync(current.running, null)) return
        val status = sessionStatusProbe(sessionId)
        val probedRunning = status?.takeIf { it.active && it.matched }?.running
        val after = _state.value
        if (after.sessionId != sessionId || !rewindFailureMayResync(after.running, probedRunning)) return
        resyncSessionFromPoll(sessionId, "rewind failure")
    }

    /**
     * Rewinds the active session at [message] (user messages only; the
     * menu hides rewind elsewhere). Seq resolution mirrors
     * [forkFromMessage]: message seq first, side map as fallback;
     * messages without a known seq fail via [onFailure].
     */
    fun rewindFromMessage(
        message: ChatMessage,
        mode: RewindMode = RewindMode.Both,
        onFailure: () -> Unit = {},
    ) {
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
        rewindFromMessage(sessionId, seq, message.text, mode, onFailure)
    }

    /**
     * Fetches the bounded file-diff preview for rewinding [message]
     * (`session.rewind_preview`). Null when the message has no resolvable
     * session/seq or the backend rejects the preview.
     */
    suspend fun rewindPreviewFromMessage(message: ChatMessage): RewindPreviewData? {
        val snapshot = _state.value
        val sessionId = snapshot.sessionId?.takeIf { it.isNotBlank() }
        val seq = message.seq ?: messageSeqById[message.id]
        val eligible = snapshot.connected && message.role == "user"
        if (sessionId == null || seq == null || !eligible) return null
        val response = sendRequest(
            "session.rewind_preview",
            Json.encodeToJsonElement(
                SessionRewindPreviewParams(sessionId = sessionId, seq = seq),
            ).jsonObject,
        )
        val result = if (response.boolOrNull("ok") == true) {
            response.resultOrNull<SessionRewindPreviewResult>()
        } else {
            null
        }
        return result?.let {
            RewindPreviewData(
                diff = it.diff,
                truncated = it.truncated,
                skippedNestedRepos = it.skippedNestedRepos,
            )
        }
    }

    private fun resetActiveSession() {
        saveCurrentDraft()
        pendingPartialArgs.clear()
        clearPendingOverflow()
        activeTurnStarted = false
        discardPendingVisualDeltas()
        currentAssistantMessageId = null
        liveTurnId = ""
        knownToolCalls.clear()
        messageSeqById.clear()
        resetReplayWatermark()
        askCoordinator.invalidateAsk()
        mcpRequestGeneration++
        _state.update {
            it.withoutContextState().copy(
                sessionId = null,
                mcpUiState = McpUiState(),
                timeline = emptyList(),
                queuedPrompts = emptyList(),
                configPending = configPendingAfterBoundary(
                    it.configPending,
                    ConfigReloadBoundary.SessionReopen,
                ),
                approval = null,
                pendingApprovals = emptyList(),
                approvalReceipt = null,
                approvalSubmitting = false,
                ask = null,
                pendingAsks = emptyList(),
                askSubmitting = false,
                running = false,
                cancelling = false,
                retryWait = null,
                sessionInfo = UiSessionInfo(),
                error = null,
                rateLimitRetryAfterMs = null,
                rateLimitDeadlineMs = null,
                phase = UiPhase.Ready,
                compactionFeedback = null,
                compactionInFlight = false,
                hookWarnings = emptyList(),
                hookPendingNextSession = false,
                sessionStats = UiSessionStats(),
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
            val sessions = response.resultOrNull<SessionListResult>()?.sessions?.mapNotNull { s ->
                val id = s.id
                if (id.isBlank()) {
                    null
                } else {
                    UiSession(
                        id = id,
                        createdAt = s.createdAt,
                        workspace = s.workspace,
                        title = s.title.orEmpty(),
                        lastActivityAt = s.lastActivityAt,
                        fileSizeBytes = s.fileSizeBytes,
                        messageCount = s.messageCount,
                        model = s.model.orEmpty(),
                        corrupt = s.corrupt,
                    )
                }
            }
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


    private fun resetReplayWatermark(sessionId: String? = null, maxSeq: Long = -1L) {
        lastReplayedSessionId = sessionId
        lastReplayedSeq = maxSeq
    }



    fun quoteMessageText(text: String) {
        _state.update { state ->
            val next = quoteMessageInput(text, state.input) ?: return@update state
            state.copy(input = next)
        }
    }

    fun quoteMessage(message: ChatMessage) = quoteMessageText(message.text)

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
        val thinkingLevel = effectiveThinkingLevel(snapshot)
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
                    retryWait = null,
                    approval = null,
                    pendingApprovals = emptyList(),
                    approvalReceipt = null,
                    ask = null,
                    pendingAsks = emptyList(),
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
                            thinkingLevel = thinkingLevel,
                            attachments = attachments.map { attachment ->
                                Attachment(
                                    kind = attachment.kind,
                                    mime = attachment.mime,
                                    name = attachment.name.takeIf { it.isNotBlank() },
                                    dataBase64 = attachment.dataBase64,
                                    stagedPath = attachment.stagedPath.takeIf { it.isNotBlank() },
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
                DiagLog.w(
                    "viewmodel",
                    "send_transport_failed",
                    "send transport failure",
                    mapOf(
                        "err" to failure.javaClass.simpleName,
                        "msg" to (failure.message ?: ""),
                    ),
                    failure,
                )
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
                val promptResult = response.resultOrNull<TurnPromptResult>()
                promptResult?.seq?.let { seq ->
                    messageSeqById["user-$promptId"] = seq
                }
                // Send-while-running ack without a seq: the engine queued
                // the steer (seq=None reply) instead of journaling it.
                // Show a removable chip keyed by prompt_id until the live
                // user.message journals it (or queue.list reconciliation
                // after a cancelled finish drops it). A seq-bearing ack
                // means the prompt already journaled — no chip.
                if (queuedWhileRunning && promptResult?.seq == null) {
                    val queuedTurnId = promptResult?.turnId.orEmpty()
                    _state.update { state ->
                        // Recheck liveness at chip-add time: the send
                        // captured queuedWhileRunning, but the turn may
                        // have finished before this ack lands — then the
                        // prompt journaled (seq path) or drops via
                        // queue-list reconciliation, never a phantom chip.
                        val stale = state.sessionId != sessionId || !state.running
                        val duplicate = state.queuedPrompts.any { it.promptId == promptId } ||
                            messageSeqById.containsKey("user-$promptId")
                        if (stale || duplicate) {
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
                val pendingBefore = _state.value.pendingAttachments
                val updated = _state.updateAndGet { state ->
                    stateAfterSendFailure(
                        state = state,
                        restore = SendFailureRestore(
                            sessionId = sessionId,
                            queuedWhileRunning = queuedWhileRunning,
                            text = text,
                            attachments = attachments,
                            optimisticId = optimisticId,
                            errorText = responseError(response),
                        ),
                    )
                }
                // Files past the restore cap (or left unrestored by
                // the session guard) are orphans; derive them from
                // the committed state, not inside the transform. After
                // a session switch only the failed send's own files
                // orphan — pendingBefore belongs to the new session.
                deleteStagedAttachments(
                    stagedAttachmentsAfterSendFailure(
                        attachments = attachments,
                        pendingBefore = pendingBefore,
                        keptPending = updated.pendingAttachments,
                        sessionMatched = updated.sessionId == sessionId,
                    ),
                )
            }
        }
    }

    fun cancelTurn() {
        val snapshot = _state.value
        if (!snapshot.running || snapshot.cancelling) return
        if (snapshot.sessionBusy) return
        val sessionId = snapshot.sessionId ?: return
        // Stop during a retry sleep hides the ephemeral wait at once; the
        // engine's cancel select aborts the sleep and lands turn.finished.
        _state.update { it.copy(cancelling = true, retryWait = null) }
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
                _state.update { state ->
                    if (state.sessionId == sessionId) {
                        state.copy(cancelling = false, error = responseError(response))
                    } else {
                        state
                    }
                }
            }
        }
    }



    /** Remove one queued prompt (mini-bar ×): asks the engine to drop it via
     * `queue.drop`. Only a `dropped: true` ack removes the chip; with
     * [restoreToDraft] true its text returns to the draft (abort-reconcile
     * semantics), while mini-bar × passes false so dropping never edits the
     * composer. `dropped: false` means the prompt already journaled (its
     * live `user.message` removes the chip) or was abort-dropped (the
     * cancelled-finish reconciliation settles it), so restoring here would
     * duplicate a journaled message. */
    fun dropQueuedPrompt(promptId: String, restoreToDraft: Boolean = true) {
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
                DiagLog.w(
                    "viewmodel",
                    "queue_drop_transport_failed",
                    "queue.drop transport failure",
                    mapOf(
                        "err" to failure.javaClass.simpleName,
                        "msg" to (failure.message ?: ""),
                        "promptId" to promptId,
                    ),
                    failure,
                )
                buildJsonObject {
                    put("ok", false)
                    putJsonObject("error") {
                        put("code", "Internal")
                        put("message", failure.message ?: "drop failed")
                    }
                }
            }
            if (response.boolOrNull("ok") == true) {
                if (response.resultOrNull<QueueDropResult>()?.dropped == true) {
                    val pendingBefore = _state.value.pendingAttachments
                    val chipPresentBefore = _state.value.queuedPrompts.any { it.promptId == promptId }
                    val updated = _state.updateAndGet { state ->
                        if (state.sessionId != sessionId ||
                            state.queuedPrompts.none { it.promptId == promptId }
                        ) {
                            state
                        } else {
                            stateAfterQueuedPromptDropped(state, promptId, restoreToDraft)
                        }
                    }
                    if (updated.sessionId == sessionId && chipPresentBefore) {
                        // Restored-cap trims and the no-restore drop
                        // both orphan staged files; delete them. (A
                        // chip already journaled away keeps its files
                        // for the live bubble preview.)
                        deleteStagedAttachments(
                            orphanedStagedAttachmentsAfterDrop(
                                chipAttachments = chip.attachments,
                                pendingBefore = pendingBefore,
                                keptPending = updated.pendingAttachments,
                                restoreToDraft = restoreToDraft,
                            ),
                        )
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
    private suspend fun fetchQueuedAfterCancel(sessionId: String): List<UiQueuedPrompt>? {
        val response = try {
            sendRequest(
                "queue.list",
                Json.encodeToJsonElement(QueueListParams(sessionId = sessionId)).jsonObject,
            )
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            DiagLog.w(
                "viewmodel",
                "queue_list_reconcile_failed",
                "queue.list reconciliation failed: ${failure.message}",
                mapOf(
                    "err" to failure.javaClass.simpleName,
                    "msg" to (failure.message ?: ""),
                ),
                failure,
            )
            null
        }
        if (response?.boolOrNull("ok") != true) return null
        return response.resultOrNull<QueueListResult>()?.queue
            ?.mapNotNull { entry ->
                val pid = entry.promptId.takeIf { it.isNotBlank() }
                    ?: return@mapNotNull null
                UiQueuedPrompt(
                    promptId = pid,
                    text = entry.text,
                    turnId = entry.turnId,
                    attachments = entry.attachments.toUiAttachments(),
                )
            }
            .orEmpty()
    }

    private fun reconcileQueuedPromptsAfterCancel() {
        if (_state.value.queuedPrompts.isEmpty()) return
        val sessionId = _state.value.sessionId ?: return
        viewModelScope.launch {
            repeat(2) { pass ->
                if (pass > 0) delay(500)
                if (_state.value.sessionId != sessionId) return@launch
                if (_state.value.queuedPrompts.isEmpty()) return@launch
                val knownPromptIds = _state.value.queuedPrompts.map { it.promptId }.toSet()
                val serverQueue = fetchQueuedAfterCancel(sessionId) ?: return@repeat
                val beforeState = _state.value
                val updated = _state.updateAndGet { state ->
                    if (state.sessionId != sessionId) {
                        state
                    } else {
                        reconciledQueueAfterCancel(state, serverQueue, knownPromptIds)
                    }
                }
                deleteStagedAttachments(
                    stagedAttachmentsAfterCancelReconcile(
                        beforeState = beforeState,
                        updatedSessionId = updated.sessionId,
                        sessionId = sessionId,
                        serverQueue = serverQueue,
                        knownPromptIds = knownPromptIds,
                    ),
                )
            }
        }
    }

    fun respondApproval(choice: ApprovalChoice, denyReason: String?) =
        askCoordinator.respondApproval(choice, denyReason)

    fun stopApprovals() = askCoordinator.stopApprovals()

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
        clearPendingOverflow()
        activeTurnStarted = false
        discardPendingVisualDeltas()
        currentAssistantMessageId = null
        liveTurnId = ""
        knownToolCalls.clear()
        messageSeqById.clear()
        resetReplayWatermark()
        askCoordinator.invalidateAsk()
        mcpRequestGeneration++
        sessionBusyOwners.reset()
        _state.update {
            it.withoutContextState().copy(
                connecting = true,
                connected = false,
                sessionId = null,
                drillStack = emptyList(),
                timeline = emptyList(),
                queuedPrompts = emptyList(),
                sessions = emptyList(),
                sessionsLoading = false,
                sessionBusy = false,
                running = false,
                cancelling = false,
                approval = null,
                pendingApprovals = emptyList(),
                approvalSubmitting = false,
                approvalReceipt = null,
                ask = null,
                pendingAsks = emptyList(),
                askSubmitting = false,
                retryWait = null,
                rateLimitRetryAfterMs = null,
                rateLimitDeadlineMs = null,
                mcpUiState = McpUiState(),
                sessionInfo = UiSessionInfo(),
                phase = UiPhase.Connecting,
                error = null,
                compactionFeedback = null,
                compactionInFlight = false,
                hookWarnings = emptyList(),
                hookPendingNextSession = false,
                sessionStats = null,
                turnSummaries = emptyList(),
            ).dismissSessionsDestination()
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
        restorePermissionAndThinkingPreferences()
        routerSession.primeSecretCaches()
        _state.update { it.copy(connected = true, userStopped = false) }
        routerSession.primeModels().fold(
            onSuccess = { options ->
                // An empty success here usually means the router
                // catalog snapshot has not landed yet (connect does
                // not wait for router readiness); retry in the
                // background without wiping a previously loaded
                // model list/selection.
                if (options.isEmpty()) {
                    routerSession.scheduleModelRefreshRetry()
                } else {
                    routerSession.applyModelOptions(options)
                }
            },
            onFailure = { failure ->
                _state.update {
                    it.copy(
                        modelsLoading = false,
                        error = failure.message ?: "failed to load models",
                    )
                }
                routerSession.scheduleModelRefreshRetry()
            },
        )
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

    private suspend fun fetchModelOptions(): Result<List<ChatModelOption>> {
        val response = sendRequest("models.list", buildJsonObject {})
        if (response.boolOrNull("ok") != true) {
            return Result.failure(IllegalStateException(responseError(response, quiet = true)))
        }
        val models = response.resultOrNull<ModelsListResult>()?.models
            ?: return Result.success(emptyList())
        val options = models.mapNotNull { model ->
            val id = model.id.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            val provider = model.ownedBy?.takeIf { it.isNotBlank() }.orEmpty()
            val displayName = model.displayName?.takeIf { it.isNotBlank() }.orEmpty()
            ChatModelOption(
                provider = provider,
                modelId = id,
                displayName = displayName,
                reasoning = model.reasoning,
                thinkingLevels = model.thinkingLevels.orEmpty()
                    .map { it.trim().lowercase() }
                    .filter { it.isNotEmpty() }
                    .distinct(),
                inputModalities = model.input.orEmpty()
                    .map { it.trim() }.filter { it.isNotEmpty() },
                contextWindow = model.contextWindow,
                maxOutputTokens = model.maxOutputTokens,
                cost = model.cost?.let { c ->
                    val cost = ChatModelCost(
                        input = c.input,
                        output = c.output,
                        cacheRead = c.cacheRead,
                        cacheWrite = c.cacheWrite,
                    )
                    if (cost.input == null && cost.output == null &&
                        cost.cacheRead == null && cost.cacheWrite == null
                    ) {
                        null
                    } else {
                        cost
                    }
                },
            )
        }
        return Result.success(options)
    }

    private suspend fun createSession() {
        val response = sendRequest("session.create", Json.encodeToJsonElement(SessionCreateParams()).jsonObject)
        if (response.boolOrNull("ok") != true) {
            _state.update { it.copy(error = responseError(response)) }
            return
        }
        val header = response.resultOrNull<SessionResult>()?.session?.header
            ?.takeIf { it.sessionId.isNotBlank() }
        if (header == null) {
            _state.update { it.copy(error = "session.create returned no session id") }
            return
        }
        openCreatedSession(header)
        fetchSessions()
    }

    private suspend fun openCreatedSession(header: SessionHeader) {
        val sessionId = header.sessionId
        saveCurrentDraft()
        pendingPartialArgs.clear()
        clearPendingOverflow()
        runtime.setLastOpenedSessionId(sessionId)
        activeTurnStarted = false
        discardPendingVisualDeltas()
        currentAssistantMessageId = null
        messageSeqById.clear()
        knownToolCalls.clear()
        resetReplayWatermark(sessionId)
        askCoordinator.invalidateAsk()
        mcpRequestGeneration++
        _state.update {
            it.withoutContextState().copy(
                sessionId = sessionId,
                mcpUiState = McpUiState(),
                timeline = emptyList(),
                queuedPrompts = emptyList(),
                configPending = configPendingAfterBoundary(
                    it.configPending,
                    ConfigReloadBoundary.SessionReopen,
                ),
                approval = null,
                pendingApprovals = emptyList(),
                approvalReceipt = null,
                approvalSubmitting = false,
                ask = null,
                pendingAsks = emptyList(),
                askSubmitting = false,
                running = false,
                cancelling = false,
                retryWait = null,
                sessionInfo = UiSessionInfo(
                    workspace = header.workspace,
                    createdAt = header.createdAt,
                    lastSeq = -1L,
                    interruptedCalls = 0,
                    interruptedTurns = 0,
                ),
                error = if (it.models.isEmpty()) it.error else null,
                phase = UiPhase.Ready,
                sessionStats = UiSessionStats(),
                turnSummaries = emptyList(),
                compactionFeedback = null,
                compactionInFlight = false,
                hookWarnings = emptyList(),
                hookPendingNextSession = false,
                input = "",
                pendingAttachments = emptyList(),
            ).dismissSessionsDestination()
        }
        // Same post-open hook sync as openSessionInternal (the create
        // response carries no hook warnings either).
        viewModelScope.launch { sessionStatusProbe(sessionId) }
    }

    /** Idle fence shared by every immediate overflow resync: the mark
     *  must name the active session, no snapshot open may be in
     *  flight, no approval/ask gate may be up, and the runtime must
     *  be connected. Review F3: also `!running` and no turn RPC in
     *  flight — a mid-turn resync would clear the running flags over
     *  a snapshot with no partial deltas and freeze the stream; the
     *  stale-running quiet-window probe handles the `running` case. */
    private fun canResyncOverflowNow(sessionId: String?): Boolean =
        overflowResyncEligible(_state.value, foreground, inFlightTurnRpcs, sessionId)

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
        val busy = acquireSessionBusy()
        return try {
            openSessionInternal(sessionId)
            true
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            DiagLog.w(
                "viewmodel",
                "poll_resync_failed",
                "poll: resync after $source failed: ${failure.message}",
                mapOf(
                    "source" to source,
                    "err" to failure.javaClass.simpleName,
                    "msg" to (failure.message ?: ""),
                ),
                failure,
            )
            false
        } finally {
            releaseSessionBusy(busy)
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
    private suspend fun sessionStatusProbe(sessionId: String): SessionStatusResult? {
        val response =
            withTimeoutOrNull(SESSION_STATUS_PROBE_TIMEOUT_MS) {
                sendRequest(
                    "session.status",
                    buildJsonObject { put("session_id", sessionId) },
                )
            }
        val result = if (response == null || response.boolOrNull("ok") != true) {
            null
        } else {
            response.resultOrNull<SessionStatusResult>()
        }
        _state.update { state -> stateAfterSessionStatusProbe(state, sessionId, result) }
        return result
    }

    private suspend fun sessionStatusConfirmsStaleRunning(sessionId: String): Boolean =
        sessionStatusConfirmsStale(sessionStatusProbe(sessionId))

    /** Pending-overflow deadline probe (PLAN 1.3). Returns true when the
     *  mark was answered authoritatively and should be cleared. */
    private suspend fun pendingOverflowDeadlineProbe(sessionId: String): Boolean {
        val status = sessionStatusProbe(sessionId)
            ?.takeIf { sessionId == _state.value.sessionId }
        if (status == null) return false
        val decision = pendingGateProbeDecision(status)
        DiagLog.w(
            "viewmodel",
            "overflow_deadline_probe",
            "poll: overflow deadline probe decision=$decision running=${status.running}" +
                " gates=${status.pendingGates.size}",
        )
        return when (decision) {
            PendingGateProbeDecision.IGNORE -> false
            PendingGateProbeDecision.KEEP_LIVE_TURN -> {
                // Engine answers: the turn is still live and has no
                // pending gate. Never reset the active stream to idle;
                // the mark is reconciled, so stop re-probing it.
                true
            }
            PendingGateProbeDecision.SKIP_IDLE_SYNCED -> {
                // Proven idle+synced: nothing to resync, mark settles.
                true
            }
            PendingGateProbeDecision.RESTORE_GATES -> {
                askCoordinator.reconcileFromStatus(sessionId, status) {}
                true
            }
            PendingGateProbeDecision.RESYNC -> {
                resyncSessionFromPoll(sessionId, "bridge overflow (deadline, turn ended)")
            }
        }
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
                // Background: no Binder drain tick — events resume
                // via the foreground probe (setForeground) instead
                // of waking the agent process every second.
                val drained = if (foreground) {
                    runtime.drainEvents()
                } else {
                    EventBatch(emptyList(), hasMore = false)
                }
                // Events arrive parsed (single envelope parse);
                // malformed envelope surfaces as transportLost below.
                val events = drained.events
                // Popped batch lost in transport (TooLarge/
                // malformed envelope/AIDL failure) must resync, not
                // masquerade as an exhausted empty batch.
                if (drained.transportLost && batchSessionId != null) {
                    markPendingOverflow(batchSessionId)
                    DiagLog.w(
                        "viewmodel",
                        "drain_transport_lost",
                        "poll: popped batch lost in transport; queueing resync",
                    )
                }
                val durableOverflow = hasDurableBridgeOverflow(events)
                val (liveEvents, bridgeOverflow) = stripBridgeOverflowMarkers(events)
                // Attribute the marker to the session active now that it
                // is observed, not batchSessionId captured before the
                // suspending drain: a switch during drain must not
                // re-fence this session's drops onto the old session.
                val overflowSessionId = if (bridgeOverflow) _state.value.sessionId else null
                if (bridgeOverflow) {
                    DiagLog.w(
                        "viewmodel",
                        "bridge_overflow_markers_dropped",
                        "poll: dropped ${events.size - liveEvents.size} bridge.overflow marker(s)",
                        mapOf("count" to (events.size - liveEvents.size)),
                    )
                }
                // Liveness for the stale-running quiet window counts
                // only events applyEvents actually accepted for the
                // active session (post-apply, below) — events merely
                // observed in the batch but rejected (stale epoch,
                // suppressed, duplicate durable seq, other session,
                // unfenced delta) must not defer the probe.
                // While a snapshot open is in flight the
                // batch predates the snapshot; ephemeral kinds in it
                // would replay on top of the watermark. Durable kinds
                // (watermarked in acceptDurableEvent) may still flow.
                // A durable-bearing marker leads this batch by
                // bridge construction. Resync the authoritative
                // snapshot NOW, before applying any backlog event: the
                // snapshot already includes the dropped durable events,
                // and the watermark fence in applyEvents discards the
                // stale copies behind the marker. Guarded exactly like
                // the pending-overflow path below (never mid-open,
                // never against a different session); a failed resync
                // leaves the pending mark for the quiet-window probe.
                var durableResyncDone = false
                val durableResyncTarget =
                    if (durableOverflow && canResyncOverflowNow(overflowSessionId)) overflowSessionId else null
                if (durableResyncTarget != null) {
                    DiagLog.w(
                        "viewmodel",
                        "bridge_overflow_durable_resync",
                        "poll: durable overflow, resyncing before backlog apply",
                    )
                    if (resyncSessionFromPoll(durableResyncTarget, "bridge overflow (durable)")) {
                        clearPendingOverflow()
                        durableResyncDone = true
                    }
                }
                // The fence used to run a full DTO
                // decode per event here and again inside applyEvents.
                // The durable watermark set is exactly the raw `type`
                // strings of durableSeqOrNull's five kinds; sniffing
                // the already-parsed JsonObject is equivalent for the
                // fence and decodes each surviving event exactly once.
                // Review F1: a just-completed durable resync cleared
                // sessionBusy, so the fence must also engage on
                // durableResyncDone — otherwise ephemeral backlog
                // events (turn.started, deltas, tool.started) replay
                // onto the fresh snapshot with no seq fence to stop them.
                val fencedLiveEvents = if (
                    durableResyncDone || ephemeralAfterSnapshotOpen(_state.value.sessionBusy)
                ) {
                    liveEvents.filter { event -> isDurableOrOverflowRaw(event) }
                } else {
                    liveEvents
                }
                val acceptedLiveEvent = applyEvents(fencedLiveEvents, batchEpoch)
                if (acceptedLiveEvent) {
                    lastLivePollEventMs = nowMs()
                }
                if (_state.value.running && foreground) {
                    tickerMs.value = System.currentTimeMillis()
                }
                // Review F2: when the durable resync above already
                // succeeded this poll, do not restamp the pending mark
                // (the block below would immediately re-open the same
                // session a second time in this very iteration).
                if (overflowSessionId != null && !durableResyncDone) {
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
                    markPendingOverflow(overflowSessionId)
                    lastOverflowProbeMs = nowMs()
                }
                val pendingOverflowSessionId = pendingOverflowResyncSessionId
                val pollState = _state.value
                val pendingResyncReady = pendingOverflowSessionId != null &&
                    !pollState.sessionBusy &&
                    !pollState.running &&
                    pollState.approval == null &&
                    pollState.pendingApprovals.isEmpty() &&
                    pollState.ask == null &&
                    pollState.pendingAsks.isEmpty() &&
                    pollState.connected
                val overflowDeadlineReady = pendingOverflowSessionId != null &&
                    overflowDeadlineReached(nowMs(), pendingOverflowSinceMs)
                val pollQuiescent = _state.value.running &&
                    !_state.value.sessionBusy &&
                    _state.value.approval == null &&
                    _state.value.ask == null
                val pollConnectedIdle = _state.value.connected && inFlightTurnRpcs == 0
                val overflowProbeReady = overflowProbeEligible(
                    nowMs(),
                    lastLivePollEventMs,
                    lastOverflowProbeMs,
                    OVERFLOW_STALE_RUNNING_QUIET_MS,
                )
                val deadlineProbeReady = overflowDeadlineReady && pollQuiescent
                // Background: no overflow probes, deadlines or resync
                // RPCs hit :server; pending marks and the quiet
                // window survive until the foreground probe
                // (setForeground) reconciles. Conditions hoisted
                // into locals to keep the if-chain within detekt
                // ComplexCondition budgets.
                val overflowOtherSession = foreground &&
                    pendingOverflowSessionId != null &&
                    pendingOverflowSessionId != _state.value.sessionId
                val overflowDeadlineProbeDue = foreground &&
                    deadlineProbeReady &&
                    pollConnectedIdle &&
                    overflowProbeReady
                val overflowStaleRunningDue = foreground &&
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
                if (overflowOtherSession) {
                    // Session changed since the marker arrived: never
                    // resync against the wrong session.
                    clearPendingOverflow()
                } else if (foreground && pendingResyncReady) {
                    // openSessionInternal surfaces backend failures via
                    // ok:false in state (authoritative corrupt/not-found,
                    // already shown to the user) instead of throwing.
                    // Clearing on a non-throwing return therefore loses
                    // no transient failure — those throw, retain the
                    // mark, and retry on a later poll. Retaining on
                    // !ok would re-open the session every poll.
                    if (resyncSessionFromPoll(pendingOverflowSessionId, "bridge overflow")) {
                        clearPendingOverflow()
                    }
                } else if (overflowDeadlineProbeDue) {
                    // Deadline probe: the pending mark is anchored to the
                    // FIRST marker (not refreshed by later polls). Once its
                    // deadline elapsed, one non-destructive session.status
                    // decides: pending_gates non-empty -> restore missing
                    // gates (deduped by request_id); running == false ->
                    // snapshot resync; running == true && gates empty ->
                    // NEVER reset the live stream to idle. An inconclusive
                    // probe keeps the mark for a later quiet window.
                    lastOverflowProbeMs = nowMs()
                    val busy = acquireSessionBusy()
                    try {
                        val pendingId = pendingOverflowSessionId
                        if (pendingId != null && pendingOverflowDeadlineProbe(pendingId)) {
                            clearPendingOverflow()
                        }
                    } finally {
                        releaseSessionBusy(busy)
                    }
                } else if (overflowStaleRunningDue) {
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
                    val busy = acquireSessionBusy()
                    try {
                        val staleConfirmed =
                            try {
                                sessionStatusConfirmsStaleRunning(pendingOverflowSessionId)
                            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                                throw cancelled
                            } catch (failure: Exception) {
                                DiagLog.w(
                                    "viewmodel",
                                    "overflow_probe_failed",
                                    "poll: bridge overflow status probe failed: ${failure.message}",
                                    mapOf(
                                        "err" to failure.javaClass.simpleName,
                                        "msg" to (failure.message ?: ""),
                                    ),
                                    failure,
                                )
                                false
                            }
                        if (staleConfirmed &&
                            pendingOverflowResyncSessionId == pendingOverflowSessionId &&
                            _state.value.sessionId == pendingOverflowSessionId &&
                            _state.value.connected &&
                            inFlightTurnRpcs == 0
                        ) {
                            DiagLog.w(
                                "viewmodel",
                                "overflow_stale_running_resync",
                                "poll: bridge overflow left stale running; session.status confirms no running turn",
                            )
                            if (resyncSessionFromPoll(pendingOverflowSessionId, "bridge overflow (stale running)")) {
                                clearPendingOverflow()
                            }
                        }
                    } finally {
                        releaseSessionBusy(busy)
                    }
                }
                if (runtime.disconnected.value) {
                    handleDisconnected()
                    break
                }
                // A capped batch with hasMore still queued drains again
                // immediately; only an exhausted batch sleeps. An empty
                // batch never spins even if hasMore is (incorrectly) set.
                if (!drained.hasMore || events.isEmpty()) {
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
            state.pendingApprovals.isNotEmpty() ||
            state.ask != null ||
            state.pendingAsks.isNotEmpty() ||
            state.destination == AppDestination.Providers ||
            state.sessionBusy
        return if (active) POLL_INTERVAL_MS else POLL_INTERVAL_IDLE_MS
    }

    private fun handleDisconnected() {
        pendingPartialArgs.clear()
        clearPendingOverflow()
        activeTurnStarted = false
        discardPendingVisualDeltas()
        currentAssistantMessageId = null
        resetReplayWatermark()
        askCoordinator.invalidateAsk()
        mcpRequestGeneration++
        _state.update {
            it.copy(
                connected = false,
                connecting = false,
                running = false,
                mcpUiState = McpUiState(),
                cancelling = false,
                approval = null,
                pendingApprovals = emptyList(),
                approvalReceipt = null,
                approvalSubmitting = false,
                ask = null,
                pendingAsks = emptyList(),
                askSubmitting = false,
                sessionsLoading = false,
                compactionFeedback = null,
                compactionInFlight = false,
                sessionInfo = it.sessionInfo.copy(
                    lastSeq = -1L,
                    interruptedCalls = 0,
                    interruptedTurns = 0,
                ),
                phase = UiPhase.Disconnected,
                error = "server connection lost",
                timeline = finishStreaming(settleRunningTools(it.timeline)),
            ).dismissSessionsDestination()
        }
    }

    /** Applies [events] in order via [eventDecoder]; returns true when at
     *  least one event was accepted for the active session. */
    private fun applyEvents(events: List<JsonObject>, batchEpoch: Long): Boolean =
        eventDecoder.applyEvents(events, batchEpoch)

    private fun canAcceptAssistantDelta(sessionId: String): Boolean {
        val state = _state.value
        return deltaFenceAccepts(
            eventSessionId = sessionId,
            activeSessionId = state.sessionId,
            running = state.running,
            activeTurnStarted = activeTurnStarted,
        )
    }

    private fun acceptDurableEvent(event: AgentEvent): Boolean {
        val state = _state.value
        val sessionId = state.sessionId
        val seq = event.durableSeqOrNull()
        if (sessionId != null && state.connected && lastReplayedSessionId == sessionId) {
            val step = durableWatermarkStep(seq, lastReplayedSeq)
            if (step.ignored) return false
            if (step.jumped) {
                // Expected: non-watermark journal rows occupy seqs without
                // emitting live durable events; diagnostic only, no resync.
                DiagLog.d(
                    "viewmodel",
                    "durable_seq_gap",
                    "poll: durable seq jump wm=$lastReplayedSeq seq=$seq; " +
                        "non-watermark journal rows also occupy seqs, not resyncing",
                )
            }
            lastReplayedSeq = step.watermark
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

    private fun appendAssistantDelta(delta: String, turnId: String = "", stepIndex: Int = 0) {
        if (delta.isEmpty()) return
        visualDeltas.appendText(delta, turnId, stepIndex)
        scheduleVisualFlush()
    }

    private fun appendAssistantReasoning(delta: String, turnId: String = "", stepIndex: Int = 0) {
        if (delta.isEmpty()) return
        visualDeltas.appendReasoning(delta, turnId, stepIndex)
        scheduleVisualFlush()
    }

    private fun scheduleVisualFlush() {
        if (visualFlushJob?.isActive == true) return
        visualFlushJob = viewModelScope.launch {
            delay(VISUAL_FLUSH_WINDOW_MS)
            flushVisualDeltas()
        }
    }

    /** Publishes buffered deltas in ONE state mutation, preserving
     *  exact text order. Called by the visual window timer and
     *  immediately before any non-delta event is applied. */
    private fun flushVisualDeltas() {
        val runningJob = visualFlushJob
        visualFlushJob = null
        runningJob?.cancel()
        val chunks = visualDeltas.drain()
        if (chunks.isEmpty()) return
        var assignedId = currentAssistantMessageId
        _state.update { state ->
            val result = applyVisualDeltas(
                timeline = state.timeline,
                existingId = currentAssistantMessageId,
                chunks = chunks,
                fallbackTs = nowMs(),
            )
            assignedId = result.second
            // A resumed attempt supersedes any retry-wait display:
            // deltas bypass applyEvent's fold in production dispatch.
            state.copy(timeline = result.first, retryWait = null)
        }
        currentAssistantMessageId = assignedId
    }

    private fun discardPendingVisualDeltas() {
        visualFlushJob?.cancel()
        visualFlushJob = null
        visualDeltas.clear()
    }

    /** A malformed `ask.requested` frame has no DTO card; cancel the
     *  engine ask (respecting the same active-session/suppression guard
     *  as a valid ask) so the gate never waits forever. */
    private fun handleMalformedAsk(requestId: String, sessionId: String?) {
        if (
            eventSessionIgnored(
                sessionId,
                _state.value.sessionId,
                rewindController.isSuppressed(sessionId),
            )
        ) {
            return
        }
        askCoordinator.onMalformedAskRequested(requestId)
    }

    /** Applies one non-delta event; returns false when the event was
     *  ignored (other session, suppressed, duplicate durable seq,
     *  unknown type, or a blank-payload early exit) so the poll loop's
     *  liveness only counts accepted events. */
    private fun applyEvent(event: AgentEvent): Boolean {
        val eventSession = event.sessionIdOrNull()
        if (
            eventSessionIgnored(
                eventSession,
                _state.value.sessionId,
                rewindController.isSuppressed(eventSession),
            )
        ) {
            return false
        }
        // Ordering + immediacy: terminal/tool/approval/ask/error
        // events must see every buffered delta before they apply.
        flushVisualDeltas()
        if (event.durableSeqOrNull() != null && !acceptDurableEvent(event)) return false
        if (event is AgentEvent.RetryWait || _state.value.retryWait != null) {
            val now = nowMs()
            _state.update { state ->
                if (event is AgentEvent.RetryWait && (!state.running || state.cancelling)) {
                    state
                } else {
                    val next = retryWaitAfterEvent(state.retryWait, event, now)
                    if (next == state.retryWait) state else state.copy(retryWait = next)
                }
            }
        }
        when (event) {
            is AgentEvent.TurnStarted -> {
                activeTurnStarted = true
                liveTurnId = event.turnId
                // A cancel can be requested after sendMessage but before this event
                // is polled; keep `cancelling` until turn.finished or cancel failure.
                _state.update {
                    stateWithoutLastAssistantPrompt(it).copy(
                        running = true,
                        phase = UiPhase.Thinking,
                        error = null,
                        sessionStats = it.sessionStats?.copy(turns = it.sessionStats.turns + 1),
                    )
                }
            }
            is AgentEvent.AssistantDelta -> {
                if (canAcceptAssistantDelta(event.sessionId)) {
                    if (event.text.isNotEmpty()) {
                        appendAssistantDelta(event.text, event.turnId, event.stepIndex)
                    }
                }
            }
            is AgentEvent.AssistantReasoningDelta -> {
                if (canAcceptAssistantDelta(event.sessionId)) {
                    if (event.text.isNotEmpty()) {
                        appendAssistantReasoning(event.text, event.turnId, event.stepIndex)
                    }
                }
            }
            is AgentEvent.UserMessage -> {
                val promptId = event.promptId
                val optimisticId = promptId?.let { "user-$it" }
                val seq = event.seq
                val turnId = event.turnId
                if (turnId.isNotBlank()) liveTurnId = turnId
                val text = event.text
                val createdAt = event.ts.takeIf { it > 0L }

                if (optimisticId != null) {
                    messageSeqById[optimisticId] = seq
                }
                val fallbackId = "user-seq-$seq"
                if (optimisticId == null) {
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
                        stateWithoutLastAssistantPrompt(state).copy(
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
                                        seq = seq,
                                        turnId = turnId.ifBlank { entry.message.turnId },
                                        // Staged locals carry only a
                                        // stagedPath (host deletes the
                                        // file after acceptance); merge
                                        // fills their empty dataBase64
                                        // from the journaled payload.
                                        attachments = mergedUserMessageAttachments(
                                            entry.message.attachments,
                                            event.attachments,
                                        ),
                                    ),
                                )
                            },
                        )
                    } else {
                        val messageId = optimisticId ?: fallbackId
                        val chipAttachments = promptId?.let { pid ->
                            state.queuedPrompts
                                .firstOrNull { it.promptId == pid }
                                ?.attachments
                                ?.map { it.toChatAttachment() }
                        }.orEmpty()
                        stateWithoutLastAssistantPrompt(state).copy(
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
                                    text = text,
                                    createdAt = createdAt,
                                    seq = seq,
                                    turnId = turnId,
                                    attachments = mergedUserMessageAttachments(
                                        chipAttachments,
                                        event.attachments,
                                    ),
                                ),
                            ),
                        )
                    }
                }
            }
            is AgentEvent.AssistantMessage -> {
                val decoded = event
                val text = decoded.text
                val reasoning = decoded.reasoning.takeIf { it.isNotEmpty() }
                val usage = decoded.usage?.toAssistantUsage()
                val parsedToolCalls = decoded.toolCalls.associate { call ->
                    call.id to ToolCallInfo(
                        call.name,
                        if (call.arguments is kotlinx.serialization.json.JsonNull) "" else call.arguments.toString(),
                    )
                }
                parsedToolCalls.forEach { (callId, info) ->
                    if (knownToolCalls[callId]?.args.isNullOrBlank()) {
                        rememberToolCall(callId, info.name, info.args)
                    } else {
                        rememberToolCall(callId, info.name, null)
                    }
                }
                // Pre-id streamed fragments for this turn are superseded
                // by the complete calls above.
                val messageTurnId = decoded.turnId
                if (messageTurnId.isNotEmpty()) {
                    liveTurnId = messageTurnId
                    pendingPartialArgs.keys.removeAll { it.startsWith("$messageTurnId|") }
                }
                val messageId = currentAssistantMessageId
                val assistantSeq = decoded.seq
                val fallbackMessageId = UUID.randomUUID().toString()
                val fallbackTs = nowMs()
                val nextContext = contextUpdate(decoded.context)
                // Only model-returned steps materialize: text, reasoning,
                // usage or tool calls. Blank usage-less attempts do not
                // create a step or a footer.
                val materializeAssistantRow = text.isNotEmpty() ||
                    !reasoning.isNullOrEmpty() ||
                    usage != null ||
                    decoded.toolCalls.isNotEmpty()
                _state.update { state ->
                    var timeline = state.timeline
                    var timelineChanged = false
                    // Authoritative args supersede any streamed
                    // `tool.arguments_delta` preview row for this call.
                    parsedToolCalls.forEach { (callId, info) ->
                        if (info.args.isNotBlank()) {
                            val index = timeline.indexOfFirst {
                                it is ChatTimelineItem.Tool && it.tool.id == callId
                            }
                            if (index >= 0) {
                                val updated = timeline.toMutableList()
                                val tool = (updated[index] as ChatTimelineItem.Tool).tool
                                updated[index] = ChatTimelineItem.Tool(
                                    tool.copy(
                                        name = info.name,
                                        args = info.args,
                                        argsSummary = toolArgsSummary(info.args, info.name),
                                        argsPreview = "",
                                        stepIndex = decoded.stepIndex.takeIf { it > 0 } ?: tool.stepIndex,
                                    ),
                                )
                                timeline = updated
                                timelineChanged = true
                            }
                        }
                    }
                    if (messageId != null) {
                        val index = timeline.indexOfFirst {
                            it is ChatTimelineItem.Message && it.message.id == messageId
                        }
                        if (index >= 0) {
                            val updated = timeline.toMutableList()
                            val entry = updated[index] as ChatTimelineItem.Message
                            updated[index] = ChatTimelineItem.Message(
                                entry.message.withFinalAssistantMessage(decoded, usage, fallbackTs),
                            )
                            timeline = updated
                            timelineChanged = true
                        } else if (materializeAssistantRow) {
                            timeline = timeline + ChatTimelineItem.Message(
                                assistantChatMessage(fallbackMessageId, decoded, usage, fallbackTs),
                            )
                            timelineChanged = true
                        }
                    } else if (materializeAssistantRow) {
                        timeline = timeline + ChatTimelineItem.Message(
                            assistantChatMessage(fallbackMessageId, decoded, usage, fallbackTs),
                        )
                        timelineChanged = true
                    }
                    var next = if (timelineChanged) state.copy(timeline = timeline) else state
                    next.sessionStats?.let { stats ->
                        next = next.copy(
                            sessionStats = accumulateAssistantStats(stats, usage, parsedToolCalls.size),
                        )
                    }
                    next = stateWithLastAssistantPrompt(next, decoded.usage)
                    next = stateWithLastRequestCacheRead(next, decoded.usage)
                    stateWithContextUpdate(next, nextContext)
                }
                // The branch taken above decides which id landed in the
                // timeline; record both candidates (an unused key is inert).
                messageSeqById[fallbackMessageId] = assistantSeq
                messageId?.let { messageSeqById[it] = assistantSeq }
                discardPendingVisualDeltas()
                currentAssistantMessageId = null
            }
            is AgentEvent.ToolStarted -> {
                val callId = event.callId.takeIf { it.isNotBlank() } ?: return false
                val name = event.name.takeIf { it.isNotBlank() } ?: "tool"
                val eventArgs = if (event.arguments is kotlinx.serialization.json.JsonNull) {
                    ""
                } else {
                    event.arguments.toString()
                }
                rememberToolCall(callId, name, eventArgs.takeIf { it.isNotBlank() })
                val args = eventArgs.ifBlank { knownToolCalls[callId]?.args.orEmpty() }
                val eventSummary = event.argsSummary
                val startedAt = event.ts?.takeIf { it > 0L } ?: nowMs()
                _state.update { state ->
                    val existing = state.timeline
                        .filterIsInstance<ChatTimelineItem.Tool>()
                        .firstOrNull { it.tool.id == callId }
                        ?.tool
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
                        stepIndex = event.stepIndex.takeIf { it > 0 }
                            ?: existing?.stepIndex ?: 0,
                        turnId = liveTurnId.ifBlank { existing?.turnId.orEmpty() },
                    )
                    state.copy(timeline = upsertTool(state.timeline, tool))
                }
            }
            is AgentEvent.ToolUpdate -> {
                // Live delta chunk from a still-running tool (engine
                // `tool.update`, emitted between tool.started and the
                // durable tool.result): append keyed by call_id onto
                // the running row. Updates for unknown/finished calls
                // are dropped — final output on tool.result supersedes
                // and clears partialOutput. The row lookup (not arrival
                // order) is what makes this safe if updates for
                // concurrent calls interleave.
                val callId = event.callId.takeIf { it.isNotBlank() } ?: return false
                val text = formatSubagentProgressLines(event.text, nowMs())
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
                            val capped = capTailAppend(
                                tool.partialOutput,
                                text,
                                MAX_PARTIAL_OUTPUT_CHARS,
                            )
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
            is AgentEvent.ToolArgumentsDelta -> {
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
                val turnId = event.turnId
                val slot = event.slot
                val attempt = event.attempt.toLong()
                val fragment = event.argumentsDelta
                val callId = event.callId.takeIf { it.isNotBlank() }
                val name = event.name.takeIf { it.isNotBlank() }
                if (fragment.isEmpty() && callId == null) return false
                val key = "$turnId|$attempt|$slot"
                if (callId == null) {
                    if (fragment.isNotEmpty()) {
                        val builder = pendingPartialArgs.getOrPut(key) { StringBuilder() }
                        builder.append(fragment)
                        if (builder.length > MAX_ARGS_PREVIEW_CHARS) {
                            builder.delete(0, builder.length - MAX_ARGS_PREVIEW_CHARS)
                            if (builder.isNotEmpty() && builder[0].code in 0xDC00..0xDFFF) {
                                builder.delete(0, 1)
                            }
                        }
                    }
                    return true
                }
                val seeded = pendingPartialArgs.remove(key)?.toString().orEmpty()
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
                            val preview = capTailAppend3(
                                tool.argsPreview,
                                seeded,
                                fragment,
                                MAX_ARGS_PREVIEW_CHARS,
                            )
                            state.copy(
                                timeline = state.timeline.mapIndexed { i, entry ->
                                    if (i == index) {
                                        ChatTimelineItem.Tool(
                                            tool.copy(
                                                name = name ?: tool.name,
                                                argsPreview = preview,
                                                turnId = turnId.ifBlank { tool.turnId },
                                                stepIndex = event.stepIndex.takeIf { it > 0 }
                                                    ?: tool.stepIndex,
                                            ),
                                        )
                                    } else {
                                        entry
                                    }
                                },
                            )
                        }
                    } else {
                        val preview = capTailAppend(seeded, fragment, MAX_ARGS_PREVIEW_CHARS)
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
                                turnId = turnId.ifBlank { liveTurnId },
                                stepIndex = event.stepIndex,
                            )
                            state.copy(timeline = state.timeline + ChatTimelineItem.Tool(tool))
                        }
                    }
                }
            }
            is AgentEvent.ToolResult -> {
                val decodedResult = event
                val callId = decodedResult.callId.takeIf { it.isNotBlank() } ?: return false
                val ok = decodedResult.ok
                val truncated = decodedResult.truncated
                val editContextBefore = decodedResult.editContextBefore.orEmpty()
                val editContextAfter = decodedResult.editContextAfter.orEmpty()
                val detailsJson = decodedResult.details
                    ?.let { if (it is kotlinx.serialization.json.JsonNull) "" else it.toString() }
                    .orEmpty()
                val text = toolResultText(ok, decodedResult.content, decodedResult.error)
                val errorCode = decodedResult.error?.code?.name.orEmpty()
                val ts = decodedResult.ts.takeIf { it > 0L }
                val durationMs = decodedResult.durationMs
                val known = knownToolCalls[callId]
                if (!ok) {
                    DiagLog.w(
                        "viewmodel",
                        "tool_result_failed",
                        "tool.result failed tool=${known?.name.orEmpty()} call_id=$callId",
                        mapOf(
                            "tool" to known?.name.orEmpty(),
                            "callId" to callId,
                            "errorCode" to errorCode,
                        ),
                    )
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
                            startedAt = existing.startedAt ?: existing.createdAt
                                ?: durationMs?.let { d -> (ts ?: nowMs()) - d },
                            finishedAt = ts
                                ?: durationMs?.let { d ->
                                    (existing.startedAt ?: existing.createdAt)?.plus(d)
                                }
                                ?: nowMs(),
                            durationMs = durationMs ?: existing.durationMs,
                            editContextBefore = editContextBefore,
                            editContextAfter = editContextAfter,
                            detailsJson = detailsJson.ifBlank { existing.detailsJson },
                            errorCode = errorCode.ifBlank { existing.errorCode },
                            argsPreview = "",
                            stepIndex = decodedResult.stepIndex.takeIf { it > 0 }
                                ?: existing.stepIndex,
                            turnId = existing.turnId.ifBlank { liveTurnId },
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
                            stepIndex = decodedResult.stepIndex,
                            turnId = liveTurnId,
                        )
                    }
                    val effectiveApprovals = state.pendingApprovals.ifEmpty { listOfNotNull(state.approval) }
                    val remainingApprovals = AskQueues.removeApprovalsForCall(effectiveApprovals, callId)
                    val headRemoved = remainingApprovals.firstOrNull()?.requestId != effectiveApprovals.firstOrNull()?.requestId
                    val effectiveAsks = state.pendingAsks.ifEmpty { listOfNotNull(state.ask) }
                    val remainingAsks = if (callId.isBlank()) {
                        effectiveAsks
                    } else {
                        AskQueues.removeAsksForCall(effectiveAsks, callId)
                    }
                    val askHeadRemoved =
                        remainingAsks.firstOrNull()?.requestId != effectiveAsks.firstOrNull()?.requestId
                    state.copy(
                        timeline = upsertTool(state.timeline, tool),
                        pendingApprovals = remainingApprovals,
                        approval = remainingApprovals.firstOrNull(),
                        approvalSubmitting = if (headRemoved) false else state.approvalSubmitting,
                        pendingAsks = remainingAsks,
                        ask = remainingAsks.firstOrNull(),
                        askSubmitting = if (askHeadRemoved) false else state.askSubmitting,
                    )
                }
            }
            is AgentEvent.ApprovalRequested -> askCoordinator.onApprovalRequested(event)
            is AgentEvent.AskRequested -> askCoordinator.onAskRequested(event)
            is AgentEvent.TurnFinished -> {
                // Turn finished supersedes any in-flight ask response:
                // a late failure must not resurrect the ask here.
                askCoordinator.invalidateAsk()
                val turnStatus = event.status
                val status = when (turnStatus) {
                    TurnStatus.Completed -> "completed"
                    TurnStatus.Cancelled -> "cancelled"
                    TurnStatus.Failed -> "failed"
                }
                val error = event.error
                val reason = event.reason
                val errorCode = error?.code?.name
                val errorMessage = error?.message ?: errorCode
                if (status == "failed") {
                    DiagLog.e(
                        "viewmodel",
                        "turn_finished_failed",
                        "turn.finished failed status=$status" +
                            " error=${errorMessage.orEmpty()} reason=${reason.orEmpty()}",
                        mapOf(
                            "status" to status,
                            "errorCode" to errorCode.orEmpty(),
                            "reason" to reason.orEmpty(),
                        ),
                    )
                } else if (status == "cancelled") {
                    DiagLog.w(
                        "viewmodel",
                        "turn_finished_cancelled",
                        "turn.finished $status status=$status reason=${reason.orEmpty()}",
                        mapOf("status" to status, "reason" to reason.orEmpty()),
                    )
                }
                activeTurnStarted = false
                discardPendingVisualDeltas()
                currentAssistantMessageId = null
                pendingPartialArgs.clear()
                val noticeCreatedAt = event.ts.takeIf { it > 0L } ?: nowMs()
                _state.update { state ->
                    val notice = timelineProjector.turnNotice(
                        status = status,
                        errorCode = errorCode,
                        errorMessage = errorMessage,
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
                    // End-of-turn context refresh: a completed turn's
                    // prompt load comes from its LAST single request
                    // against the stored engine-reported window, so a
                    // context-less final reply still refreshes the pill.
                    // The turn
                    // summary's cross-step Σ is never used here.
                    // Failed/cancelled turns fold nothing (no invented
                    // data); the breakdown estimate is untouched.
                    val withContext = stateWithTurnFinishedContext(state, turnStatus)
                    // Every finish (cancelled included) drops the ask
                    // queue: the engine dropped those gates with the
                    // turn, so a surviving head would hang the UI in
                    // Paused, block overflow resync, and pin the poll
                    // to the fast cadence.
                    state.copy(
                        running = false,
                        cancelling = false,
                        retryWait = null,
                        phase = when (turnStatus) {
                            TurnStatus.Completed -> UiPhase.Completed
                            TurnStatus.Cancelled -> UiPhase.Cancelled
                            TurnStatus.Failed -> UiPhase.Error
                        },
                        approval = null,
                        pendingApprovals = emptyList(),
                        approvalReceipt = null,
                        approvalSubmitting = false,
                        ask = null,
                        pendingAsks = emptyList(),
                        askSubmitting = false,
                        timeline = nextTimeline,
                        turnSummaries = applyTurnFinishedSummary(
                            state.turnSummaries,
                            event.summary,
                        ),
                        contextPercent = withContext.contextPercent,
                        contextUsedTokens = withContext.contextUsedTokens,
                        rateLimitRetryAfterMs = if (turnStatus == TurnStatus.Failed) {
                            error?.retryAfterMs?.takeIf { it > 0L }
                        } else {
                            null
                        },
                        rateLimitDeadlineMs = if (turnStatus == TurnStatus.Failed) {
                            error?.retryAfterMs?.takeIf { it > 0L }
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
                if (turnStatus == TurnStatus.Cancelled) {
                    reconcileQueuedPromptsAfterCancel()
                }
            }
            is AgentEvent.SessionRenamed -> {
                // Durable rename: refresh the sessions-list title from the
                // event (queued mid-turn renames land here after the turn;
                // idle renames already set it optimistically — same value).
                val renamedSessionId = event.sessionId
                val newTitle = event.title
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
            is AgentEvent.SessionRewound -> {
                // Journal truncated before target_seq (running turn was
                // cancelled first). The authoritative timeline + watermark
                // reset arrive via the session.open reload in
                // rewindFromMessage; here just clear transient turn state
                // so the UI unblocks if the live event is polled first.
                // Timeline truncation itself is NOT done locally (tool/
                // notice rows carry no reliable seq to cut on).
                activeTurnStarted = false
                discardPendingVisualDeltas()
                currentAssistantMessageId = null
                liveTurnId = ""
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
                        pendingAsks = emptyList(),
                        askSubmitting = false,
                        phase = UiPhase.Ready,
                        configPending = configPendingAfterEvent(it.configPending, event),
                    )
                }
            }
            is AgentEvent.ContextCompacted -> {
                val note = timelineProjector.compactionNote(
                    // Rust skips zero token fields on the wire; mapping
                    // non-positive to null preserves the old omitted-field
                    // "Context compacted" label.
                    tokensBefore = event.tokensBefore.takeIf { it > 0L },
                    tokensAfter = event.tokensAfter.takeIf { it > 0L },
                    id = UUID.randomUUID().toString(),
                    createdAt = event.ts.takeIf { it > 0L } ?: nowMs(),
                )
                val usage = event.usage?.toAssistantUsage()
                val compactionFeedback = compactionFeedbackFor(
                    tokensBefore = event.tokensBefore,
                    tokensAfter = event.tokensAfter,
                )
                _state.update { state ->
                    val stats = state.sessionStats
                    val nextStats = if (usage != null && stats != null) {
                        stats.copy(
                            tokensIn = addOptionalTokens(stats.tokensIn, usage.inputTokens),
                            tokensOut = addOptionalTokens(stats.tokensOut, usage.outputTokens),
                            // Latest request cache only; UI must never
                            // accumulate cacheRead across events.
                            cacheReadTokens = usage.cacheReadTokens ?: stats.cacheReadTokens,
                            lastRequestTokensIn = usage.inputTokens ?: stats.lastRequestTokensIn,
                            reasoningTokens = addOptionalTokens(stats.reasoningTokens, usage.reasoningTokens),
                            totalTokens = addOptionalTokens(stats.totalTokens, usageTotalTokens(usage)),
                            cost = if (usage.cost != null) (stats.cost ?: 0.0) + usage.cost else stats.cost,
                            premiumRequests = addOptionalTokens(stats.premiumRequests, usage.premiumRequests),
                            durationMs = addOptionalTokens(stats.durationMs, usage.durationMs),
                        )
                    } else {
                        stats
                    }
                    state.copy(
                        timeline = state.timeline + ChatTimelineItem.Message(note),
                        sessionStats = nextStats,
                        compactionFeedback = compactionFeedback ?: state.compactionFeedback,
                        compactionInFlight = if (state.sessionId == event.sessionId) {
                            false
                        } else {
                            state.compactionInFlight
                        },
                        configPending = configPendingAfterEvent(state.configPending, event),
                    )
                }
                // Compacted percent drops now, not on the next reply;
                // a window-less compacted context keeps the prior
                // percent instead of clearing it mid-session.
                contextUpdate(event.context)?.let { update ->
                    _state.update { state ->
                        when {
                            update.percent != null -> state.copy(
                                contextPercent = update.percent,
                                contextUsedTokens = update.usedTokens,
                                contextBreakdown = update.breakdown,
                                contextWindowTokens = update.window,
                            )
                            // Percent-less compacted frame keeps the
                            // prior percent; only a provided window
                            // replaces the stored one (never null it
                            // out from under the kept percent).
                            update.breakdown != null -> state.copy(
                                contextUsedTokens = update.usedTokens,
                                contextBreakdown = update.breakdown,
                                contextWindowTokens = update.window ?: state.contextWindowTokens,
                            )
                            else -> state
                        }
                    }
                }
            }
            is AgentEvent.TtsrInjection -> {
                // Live mirror of a journaled TTSR injection: the
                // <system-reminder> already entered the engine context;
                // seq is not a watermark, so no timeline row or state
                // change here (no invented UI).
            }
            is AgentEvent.ContextMasked -> {
                // Journaled soft-mask event: the engine already projects the
                // masked stubs into history and clears old signatures. Not a
                // watermark source (durableSeqOrNull is null); no timeline row
                // or context change here, and no parse/render crash. It is
                // an AtCompaction apply boundary for pending config keys.
                _state.update { state ->
                    val pending = configPendingAfterEvent(state.configPending, event)
                    if (pending == state.configPending) state else state.copy(configPending = pending)
                }
            }
            is AgentEvent.RetryWait -> {
                // Ephemeral retry status was folded in above: not
                // journaled, no durable seq (durableSeqOrNull is null),
                // so no timeline item and no watermark effect.
            }
            is AgentEvent.BridgeOverflow -> return false
        }
        return true
    }


    private fun rememberToolCall(callId: String, name: String?, args: String? = null) {
        if (callId.isBlank()) return
        val existing = knownToolCalls[callId]
        val resolvedName = name?.takeIf { it.isNotBlank() }
            ?: existing?.name?.takeIf { it.isNotBlank() }
            ?: "tool"
        val rawArgs = args?.takeIf { it.isNotBlank() } ?: existing?.args.orEmpty()
        val resolvedArgs = if (rawArgs.length <= MAX_KNOWN_TOOL_ARGS_CHARS) {
            rawArgs
        } else {
            rawArgs.take(MAX_KNOWN_TOOL_ARGS_CHARS) + "…[truncated]"
        }
        knownToolCalls[callId] = ToolCallInfo(resolvedName, resolvedArgs)
        if (knownToolCalls.size > MAX_KNOWN_TOOL_CALLS) {
            val oldest = knownToolCalls.keys.iterator()
            while (knownToolCalls.size > MAX_KNOWN_TOOL_CALLS && oldest.hasNext()) {
                val key = oldest.next()
                oldest.remove()
            }
        }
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
        return runCatching { Json.parseToJsonElement(response).jsonObject }
            .getOrElse { error ->
                DiagLog.w(
                    "viewmodel",
                    "invalid_runtime_response",
                    "runtime response parse failed for $method",
                    mapOf(
                        "method" to method,
                        "err" to error.javaClass.simpleName,
                        "msg" to (error.message ?: ""),
                    ),
                    error,
                )
                invalidRuntimeResponse()
            }
    }



    companion object {
        private const val POLL_INTERVAL_MS = 120L
        private const val VISUAL_FLUSH_WINDOW_MS = 40L
        private const val POLL_INTERVAL_IDLE_MS = 400L
        private const val POLL_INTERVAL_BACKGROUND_MS = 1000L
        private const val OVERFLOW_STALE_RUNNING_QUIET_MS = 30_000L
        private const val SESSION_STATUS_PROBE_TIMEOUT_MS = 5_000L
        private const val MAX_PARTIAL_OUTPUT_CHARS = 32_768
        private const val MAX_ARGS_PREVIEW_CHARS = 8_192

        fun factory(runtime: AgentRuntime, resources: Resources): ViewModelProvider.Factory =
            object : ViewModelProvider.Factory {
                @Suppress("UNCHECKED_CAST")
                override fun <T : ViewModel> create(modelClass: Class<T>): T {
                    return AgentChatViewModel(runtime, resources) as T
                }
            }
    }
}

/** Deadline for the pending-overflow `session.status` probe: four quiet
 *  windows from the FIRST pending marker (never refreshed by later
 *  markers or polls). */
internal const val OVERFLOW_DEADLINE_MS = 120_000L

internal fun overflowDeadlineReached(nowMs: Long, pendingOverflowSinceMs: Long?): Boolean =
    pendingOverflowSinceMs != null && nowMs - pendingOverflowSinceMs >= OVERFLOW_DEADLINE_MS

/** Idle fence for an immediate overflow resync (pure): foreground
 *  only — background probes never hit the runtime — plus the
 *  active-session, no-session-op, no-running-turn, no-turn-RPC,
 *  no-gate, and connected fences. */
internal fun overflowResyncEligible(
    state: AgentChatUiState,
    foreground: Boolean,
    inFlightTurnRpcs: Int,
    sessionId: String?,
): Boolean {
    if (!foreground) return false
    return sessionId != null &&
        sessionId == state.sessionId &&
        !state.sessionBusy &&
        !state.running &&
        inFlightTurnRpcs == 0 &&
        state.approval == null &&
        state.pendingApprovals.isEmpty() &&
        state.ask == null &&
        state.pendingAsks.isEmpty() &&
        state.connected
}

/** Effect of one live event on the replay watermark. Only watermarked
 *  (durable) seqs participate: non-durable events carry no seq and are
 *  neither ignored nor advanced. A jump is diagnostic only — the journal
 *  seq space also contains rows that never emit live durable events
 *  (synthetic usage, session.renamed, ttsr_injection), so a jump alone
 *  is not evidence of transport loss. */
internal data class DurableWatermarkStep(
    val ignored: Boolean,
    val watermark: Long,
    val jumped: Boolean,
)

internal fun durableWatermarkStep(seq: Long?, lastReplayedSeq: Long): DurableWatermarkStep = when {
    durableSeqIgnored(seq, lastReplayedSeq) ->
        DurableWatermarkStep(ignored = true, watermark = lastReplayedSeq, jumped = false)
    seq == null -> DurableWatermarkStep(ignored = false, watermark = lastReplayedSeq, jumped = false)
    else -> DurableWatermarkStep(
        ignored = false,
        watermark = seq,
        jumped = durableSeqGap(seq, lastReplayedSeq),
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
