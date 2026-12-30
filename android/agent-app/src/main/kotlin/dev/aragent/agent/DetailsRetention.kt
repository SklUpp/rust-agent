package dev.aragent.agent

import dev.aragent.core.chatui.ChatTimelineItem
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

/*
 * Retention budget for per-card `detailsJson`.
 * Every card re-parses its details on each recomposition, and a long
 * session accumulated unbounded JSON strings (images details alone
 * allow 4 MiB per card). Over budget, the OLDEST finished tool rows
 * shed their details first (rendering degrades to the output-only
 * view detail-less tools already use); the row just written is never
 * shed, and running rows keep theirs.
 */

/** Total `detailsJson` chars retained across the whole timeline. */
internal const val MAX_RETAINED_DETAILS_CHARS = 8 * 1024 * 1024

/** Total `detailsJson` chars across tool rows in [timeline]. */
internal fun retainedDetailsChars(timeline: List<ChatTimelineItem>): Int =
    timeline.fold(0) { acc, entry ->
        if (entry is ChatTimelineItem.Tool) acc + entry.tool.detailsJson.length else acc
    }

/** Evicted details shed everything except a drill-in child id, so
 *  older task cards keep their open-subagent affordance. */
internal fun shedDetailsJson(detailsJson: String): String {
    if (!detailsJson.contains("child_session_id")) return ""
    val childId = runCatching {
        Json.parseToJsonElement(detailsJson).jsonObject["child_session_id"]?.jsonPrimitive?.content
    }.getOrNull() ?: return ""
    return buildJsonObject { put("child_session_id", childId) }.toString()
}

/** Applies the retention budget in ONE pass: compute the
 *  total once, walk oldest-first subtracting evicted lengths until
 *  under budget, then rebuild with a single mapIndexed. Previously
 *  each eviction rescanned + recopied the whole timeline, making a
 *  4 MiB image result on a full budget O(n·k) inside one Main-thread
 *  state update. Never evicts [keepId] or running rows. */
internal fun withDetailsRetentionBudget(
    timeline: List<ChatTimelineItem>,
    keepId: String,
): List<ChatTimelineItem> {
    var total = retainedDetailsChars(timeline)
    val result = if (total <= MAX_RETAINED_DETAILS_CHARS) {
        timeline
    } else {
        val evict = BooleanArray(timeline.size)
        for (index in timeline.indices) {
            val entry = timeline[index]
            val tool = (entry as? ChatTimelineItem.Tool)?.tool
            val evictable = tool != null &&
                tool.id != keepId &&
                !tool.running &&
                tool.detailsJson.isNotEmpty()
            if (total > MAX_RETAINED_DETAILS_CHARS && evictable) {
                evict[index] = true
                total -= tool!!.detailsJson.length
            }
        }
        if (evict.any { it }) {
            timeline.mapIndexed { index, entry ->
                if (evict[index] && entry is ChatTimelineItem.Tool) {
                    ChatTimelineItem.Tool(
                        entry.tool.copy(detailsJson = shedDetailsJson(entry.tool.detailsJson)),
                    )
                } else {
                    entry
                }
            }
        } else {
            timeline
        }
    }
    return result
}
