package dev.aragent.agent

import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatModelOption
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ToolRun
import dev.aragent.core.chatui.effectiveThinkingLevels
import dev.aragent.core.chatui.normalizeCustomThinkingLevel
import java.util.UUID

/*
 * Pure chat-state transitions extracted from the ViewModel: every
 * function here takes the current state/timeline and returns the next
 * one, with no RPC, clock (beyond an injected fallback ts), or
 * ViewModel-field access. The ViewModel owns I/O and applies these
 * transforms inside its `_state.update` calls.
 */

/** Error surfaced when the router/model list comes back empty. */
internal const val NO_MODELS_ERROR = "router returned no models"

/** Inserts [tool] at its existing row (same id) or appends it. */
internal fun upsertTool(timeline: List<ChatTimelineItem>, tool: ToolRun): List<ChatTimelineItem> {
    val index = timeline.indexOfFirst { it is ChatTimelineItem.Tool && it.tool.id == tool.id }
    val updated = if (index < 0) {
        timeline + ChatTimelineItem.Tool(tool)
    } else {
        timeline.mapIndexed { i, entry ->
            if (i == index) ChatTimelineItem.Tool(tool) else entry
        }
    }
    return withDetailsRetentionBudget(updated, keepId = tool.id)
}

/** Clears the streaming flag on every message row (turn end). */
internal fun finishStreaming(timeline: List<ChatTimelineItem>): List<ChatTimelineItem> =
    timeline.map { entry ->
        if (entry is ChatTimelineItem.Message && entry.message.streaming) {
            entry.copy(message = entry.message.copy(streaming = false))
        } else {
            entry
        }
    }

/** Drops still-streaming message rows (unjournaled partials). */
internal fun dropUnfinalizedStreaming(timeline: List<ChatTimelineItem>): List<ChatTimelineItem> =
    timeline.filterNot { entry ->
        entry is ChatTimelineItem.Message && entry.message.streaming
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
    // The streaming bubble sits at/near the tail, so scan from
    // the end; message ids are unique, so this finds the same row
    // without walking the whole history per delta.
    val index = timeline.indexOfLast {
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

/** Reasoning-delta append, mirroring [appendedAssistantDelta]: creates
 *  the streaming bubble carrying [delta] as thinking when [existingId]
 *  is null, else appends to that message's thinking. Returns the new
 *  timeline and the id in use. */
internal fun appendedAssistantReasoning(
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
            text = "",
            thinking = delta,
            streaming = true,
            createdAt = fallbackTs,
        )
        return (timeline + ChatTimelineItem.Message(message)) to id
    }
    // The streaming bubble sits at/near the tail, so scan from
    // the end; message ids are unique, so this finds the same row
    // without walking the whole history per delta.
    val index = timeline.indexOfLast {
        it is ChatTimelineItem.Message && it.message.id == existingId
    }
    if (index < 0) return timeline to existingId
    val updated = timeline.toMutableList()
    val entry = updated[index] as ChatTimelineItem.Message
    updated[index] = entry.copy(
        message = entry.message.copy(
            thinking = entry.message.thinking + delta,
            streaming = true,
        ),
    )
    return updated to existingId
}

/** Rebuilds the draft with restored queued texts prepended (mirrors
 *  the failed-send restore in sendMessage): blank draft takes the
 *  texts as-is, an already-identical draft is kept, otherwise the
 *  restored block (FIFO order) goes on top. */
internal fun restoredDraft(current: String, restoredTexts: List<String>): String {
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

/** Turn-cancelled ask queue: EVERY effective ask is marked
 *  cancelled (head and queued alike) — the engine dropped those
 *  gates with the turn, so none may surface later as a live-looking
 *  zombie prompt. Order and identity preserved. */
internal fun cancelledAskQueue(effective: List<UiAsk>): List<UiAsk> =
    effective.map { it.copy(cancelled = true) }

/** Abort-drop queue reconciliation transform: [serverQueue] (the
 *  `queue.list` snapshot) replaces the chips; texts/attachments of
 *  vanished chips return to the draft/composer staging, capped at
 *  [AttachmentLimitState.maxAttachments] with an error note when the
 *  cap bites. */
internal fun reconciledQueueAfterCancel(
    state: AgentChatUiState,
    serverQueue: List<UiQueuedPrompt>,
    knownPromptIds: Set<String> = state.queuedPrompts.map { it.promptId }.toSet(),
): AgentChatUiState {
    // Only chips known at snapshot-fetch time may be reconciled away:
    // a chip parked after the fetch (new turn started during the
    // 500ms second pass) is fresh local state the stale server
    // snapshot knows nothing about and must survive untouched.
    val vanished = state.queuedPrompts.filter { chip ->
        chip.promptId in knownPromptIds &&
            serverQueue.none { it.promptId == chip.promptId }
    }
    val fresh = state.queuedPrompts.filter { chip ->
        chip.promptId !in knownPromptIds &&
            serverQueue.none { it.promptId == chip.promptId }
    }
    val restoredAttachments = vanished.flatMap { it.attachments }
    return state.copy(
        queuedPrompts = if (fresh.isEmpty()) serverQueue else serverQueue + fresh,
        input = restoredDraft(state.input, vanished.map { it.text }),
        pendingAttachments = (restoredAttachments + state.pendingAttachments)
            .take(AttachmentLimitState.maxAttachments),
        error = if (restoredAttachments.size + state.pendingAttachments.size > AttachmentLimitState.maxAttachments) {
            "some attachments could not be restored: limit ${AttachmentLimitState.maxAttachments}"
        } else {
            state.error
        },
    )
}

/** Applies a freshly fetched model list: natural-sort, keep the
 *  current selection when it still exists (else first), clear the
 *  loading flag, and surface [NO_MODELS_ERROR] only when a non-empty
 *  previous list is replaced by an empty one. */
internal fun withModelOptions(
    state: AgentChatUiState,
    options: List<ChatModelOption>,
): AgentChatUiState {
    val sorted = options.sortedWith { x, y -> naturalModelCompare(x.modelId, y.modelId) }
    val models = sorted.map { it.modelId }
    val selected = if (sorted.isEmpty()) {
        ""
    } else {
        sorted.firstOrNull { it.modelId == state.model }?.modelId ?: sorted.first().modelId
    }
    return state.copy(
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

/** Applies a model-picker selection: resolves the option, drops a
 *  stale custom thinking level for the landed ladder, and picks the
 *  selection from the model's built-in levels (preferring "high" when
 *  a stale custom level is dropped, else the first level). A custom
 *  value equal to built-in "high" is cleared and selected as the
 *  built-in level instead of shadowing it. */
internal fun withSelectedModel(
    state: AgentChatUiState,
    selected: String,
): AgentChatUiState {
    val option = state.modelOptions.firstOrNull {
        it.modelId == selected || it.label == selected ||
            "${it.provider}/${it.modelId}" == selected
    }
    val levels = option?.effectiveThinkingLevels().orEmpty()
    val normalizedCustom = normalizeCustomThinkingLevel(state.customThinkingLevel)
    val customKept = keptCustomLevel(normalizedCustom, levels)
    val level = resolvedThinkingLevel(state, normalizedCustom, customKept, levels)
    return state.copy(
        model = selected,
        thinkingLevel = level,
        customThinkingLevel = customKept,
    )
}

/** Custom level surviving a model switch: dropped when the landed
 *  ladder declares levels it is not part of, or when it merely
 *  echoes the built-in "high". No ladder = cannot judge = kept. */
private fun keptCustomLevel(normalizedCustom: String?, levels: List<String>): String? = when {
    normalizedCustom == null -> null
    levels.isEmpty() -> normalizedCustom
    normalizedCustom !in levels -> null
    normalizedCustom == "high" -> null
    else -> normalizedCustom
}

/** Effective level after a switch: stay on a still-valid current
 *  level, else a kept custom, else the built-in fallback ("high"
 *  when a stale custom was dropped, else the first ladder level). */
private fun resolvedThinkingLevel(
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

/** Token-tracked owners of the ViewModel's session-busy fence: the fence
 *  clears only when the last owner releases, so an overlapping or nested
 *  operation cannot flip the flag off under another in-flight operation. */
internal class SessionBusyOwners {
    private val active = mutableSetOf<Long>()
    private var nextToken = 0L

    fun acquire(): Long {
        val token = ++nextToken
        active += token
        return token
    }

    /** Releases [token]; returns true when no owner remains. Unknown or
     *  duplicate tokens are ignored so they cannot clear another owner. */
    fun release(token: Long): Boolean {
        if (!active.remove(token)) return false
        return active.isEmpty()
    }

    fun reset() {
        active.clear()
    }
}
