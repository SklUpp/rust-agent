package dev.aragent.agent

import dev.aragent.core.chatui.ChatTimelineItem
import java.util.UUID

/*
 * Visual delta coalescing for fast streaming turns (ATT-45 6.1).
 *
 * The event decoder already merges consecutive text/reasoning deltas
 * within a single drained batch. Fast turns (1000+ tok/s) still drain
 * many batches per second, so the ViewModel buffers decoded deltas
 * over a short visual window (33-50 ms) and publishes them as ONE
 * state update per window. Order between text and reasoning chunks is
 * preserved exactly; a terminal/non-delta event flushes immediately.
 */

internal enum class VisualDeltaKind { Text, Reasoning }

internal data class VisualDeltaChunk(val kind: VisualDeltaKind, val text: String)

/** Ordered, adjacent-merged accumulator of pending visual deltas. */
internal class VisualDeltaBuffer {
    private val chunks = ArrayDeque<VisualDeltaChunk>()

    fun appendText(delta: String) {
        if (delta.isEmpty()) return
        append(VisualDeltaKind.Text, delta)
    }

    fun appendReasoning(delta: String) {
        if (delta.isEmpty()) return
        append(VisualDeltaKind.Reasoning, delta)
    }

    private fun append(kind: VisualDeltaKind, delta: String) {
        val last = chunks.lastOrNull()
        if (last != null && last.kind == kind) {
            chunks[chunks.lastIndex] = last.copy(text = last.text + delta)
        } else {
            chunks.addLast(VisualDeltaChunk(kind, delta))
        }
    }

    fun isEmpty(): Boolean = chunks.isEmpty()

    /** Returns every pending chunk in arrival order and clears the buffer. */
    fun drain(): List<VisualDeltaChunk> {
        if (chunks.isEmpty()) return emptyList()
        val out = chunks.toList()
        chunks.clear()
        return out
    }

    fun clear() {
        chunks.clear()
    }
}

/** Applies ordered [chunks] to [timeline] in a single pure transform
 *  (one ViewModel state emission per visual window). */
internal fun applyVisualDeltas(
    timeline: List<ChatTimelineItem>,
    existingId: String?,
    chunks: List<VisualDeltaChunk>,
    fallbackTs: Long,
    newId: () -> String = { UUID.randomUUID().toString() },
): Pair<List<ChatTimelineItem>, String> {
    var currentTimeline = timeline
    var currentId = existingId
    for (chunk in chunks) {
        val result = when (chunk.kind) {
            VisualDeltaKind.Text -> appendedAssistantDelta(
                timeline = currentTimeline,
                existingId = currentId,
                delta = chunk.text,
                fallbackTs = fallbackTs,
                newId = newId,
            )
            VisualDeltaKind.Reasoning -> appendedAssistantReasoning(
                timeline = currentTimeline,
                existingId = currentId,
                delta = chunk.text,
                fallbackTs = fallbackTs,
                newId = newId,
            )
        }
        currentTimeline = result.first
        currentId = result.second
    }
    return currentTimeline to (currentId ?: "")
}
