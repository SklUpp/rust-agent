package dev.aragent.agent

import dev.aragent.core.chatui.ChatTimelineItem

/*
 * Wave 2 (audit A8): retention budget for per-card `detailsJson`.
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
