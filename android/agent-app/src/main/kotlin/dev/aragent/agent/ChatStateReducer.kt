package dev.aragent.agent

import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatModelOption
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ToolRun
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

/**
 * Wave 2 (audit A8): total `detailsJson` chars retained across the
 * timeline. Every card re-parses its details on each recomposition,
 * and a long session accumulated unbounded JSON strings (images
 * details alone allow 4 MiB). Over budget, the OLDEST finished tool
 * rows shed their details first (rendering degrades to the
 * output-only view detail-less tools already use); the row just
 * written is never shed, and running rows keep theirs.
 */
internal const val MAX_RETAINED_DETAILS_CHARS = 8 * 1024 * 1024

/** Total `detailsJson` chars across tool rows in [timeline]. */
internal fun retainedDetailsChars(timeline: List<ChatTimelineItem>): Int =
    timeline.fold(0) { acc, entry ->
        if (entry is ChatTimelineItem.Tool) acc + entry.tool.detailsJson.length else acc
    }

/** Applies the retention budget: while the total exceeds
 *  [MAX_RETAINED_DETAILS_CHARS], clear `detailsJson` on the oldest
 *  finished tool row that still has one (never [keepId]). */
internal fun withDetailsRetentionBudget(
    timeline: List<ChatTimelineItem>,
    keepId: String,
): List<ChatTimelineItem> {
    var entries = timeline
    while (retainedDetailsChars(entries) > MAX_RETAINED_DETAILS_CHARS) {
        val evictIndex = entries.indexOfFirst { entry ->
            entry is ChatTimelineItem.Tool &&
                entry.tool.id != keepId &&
                !entry.tool.running &&
                entry.tool.detailsJson.isNotEmpty()
        }
        if (evictIndex < 0) break
        entries = entries.mapIndexed { i, entry ->
            if (i == evictIndex && entry is ChatTimelineItem.Tool) {
                ChatTimelineItem.Tool(entry.tool.copy(detailsJson = ""))
            } else {
                entry
            }
        }
    }
    return entries
}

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

/** Tail-cap for streamed preview buffers: keeps at most [max]
 *  chars, dropping a leading lone surrogate left by the cut. */
internal fun capTail(text: String, max: Int): String {
    if (text.length <= max) return text
    val tail = text.takeLast(max)
    return if (tail.isNotEmpty() && tail[0].code in 0xDC00..0xDFFF) tail.substring(1) else tail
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

/** Abort-drop queue reconciliation transform: [serverQueue] (the
 *  `queue.list` snapshot) replaces the chips; texts/attachments of
 *  vanished chips return to the draft/composer staging, capped at
 *  [MAX_PENDING_ATTACHMENTS] with an error note when the cap bites. */
internal fun reconciledQueueAfterCancel(
    state: AgentChatUiState,
    serverQueue: List<UiQueuedPrompt>,
): AgentChatUiState {
    val vanished = state.queuedPrompts.filter { chip ->
        serverQueue.none { it.promptId == chip.promptId }
    }
    val restoredAttachments = vanished.flatMap { it.attachments }
    return state.copy(
        queuedPrompts = serverQueue,
        input = restoredDraft(state.input, vanished.map { it.text }),
        pendingAttachments = (restoredAttachments + state.pendingAttachments)
            .take(MAX_PENDING_ATTACHMENTS),
        error = if (restoredAttachments.size + state.pendingAttachments.size > MAX_PENDING_ATTACHMENTS) {
            "some attachments could not be restored: limit $MAX_PENDING_ATTACHMENTS"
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
