package dev.aragent.core.chatui

/*
 * Tool-string truncation helpers extracted from ToolPresentation.kt:
 * pure functions with no Compose dependency; internal visibility is
 * module-wide in Kotlin, so the move changes zero call sites.
 */

/** Char budget for the single collapsed input line (variant A). */
internal const val COLLAPSED_INPUT_MAX_CHARS = 52

/** Grep header limit: the engine default `limit` and the `N+` cap agree. */
internal const val GREP_HEADER_LIMIT_CAP = 100

/** Eval duration facts (slot 3 + fallback) show above this wall time;
 *  package 3 keeps every positive duration (12ms shown like the mockup). */
internal const val EVAL_DURATION_FACT_MIN_MS = 0L

/** Head share of the middle-truncate budget (tail gets the rest). */
private const val MIDDLE_TRUNCATE_HEAD_SHARE = 0.6

/** Smallest [middleTruncate] bound that still shows head + `…` + tail. */
private const val MIDDLE_TRUNCATE_MIN_CHARS = 4

private fun extensionStartOf(text: String): Int {
    val lastSlash = text.lastIndexOf('/')
    val lastDot = text.lastIndexOf('.')
    val extStart = if (hasExtensionAfter(lastDot, lastSlash, text)) lastDot else -1
    return extStart
}

private fun hasExtensionAfter(lastDot: Int, lastSlash: Int, text: String): Boolean {
    val afterSlash = lastDot > lastSlash
    val notLeading = lastDot > 0
    val notTrailing = lastDot < text.length - 1
    val extClean = text.substring(lastDot + 1).none { it.isWhitespace() || it == '/' }
    return afterSlash && notLeading && notTrailing && extClean
}

/**
 * Middle-truncate [text] to at most [maxChars]: head ~60% + `…` + tail ~40%
 * (OMP middle-truncation principle, edit/renderer.ts:243-256). For
 * path-like text the tail is extended (head shrunk) so the file extension
 * (`.ext` after the last `/`) survives whole. No-op when already short.
 */
internal fun middleTruncate(text: String, maxChars: Int = COLLAPSED_INPUT_MAX_CHARS): String {
    val result = if (maxChars < MIDDLE_TRUNCATE_MIN_CHARS || text.length <= maxChars) {
        text
    } else {
        val budget = maxChars - 1 // reserve the ellipsis
        var headLen = (budget * MIDDLE_TRUNCATE_HEAD_SHARE).toInt()
        var tailLen = budget - headLen
        // Path rule (edit/write): preserve the whole basename+extension
        // at the tail whenever the budget allows; otherwise preserve the
        // extension alone.
        val nameStart = text.lastIndexOf('/') + 1
        val nameLen = text.length - nameStart
        if (nameStart > 0 && nameLen > tailLen && nameLen <= budget - 1) {
            tailLen = nameLen
            headLen = budget - tailLen
        }
        val extStart = extensionStartOf(text)
        if (extStart >= 0) {
            val extLen = text.length - extStart
            if (extLen > tailLen) {
                tailLen = extLen.coerceAtMost(budget - 1)
                headLen = budget - tailLen
            }
        }
        text.substring(0, headLen) + "…" + text.substring(text.length - tailLen)
    }
    return result
}
/** End-truncate [text] to at most [maxChars] (`head…`): the ellipsis is
 *  always trailing, never leading. Used for the todo segment so a long
 *  task/phase line keeps its start instead of a middle-cut head+tail. */
internal fun endTruncate(text: String, maxChars: Int = COLLAPSED_INPUT_MAX_CHARS): String {
    val result = when {
        maxChars < 1 || text.length <= maxChars -> text
        maxChars == 1 -> "…"
        else -> text.take(maxChars - 1) + "…"
    }
    return result
}

/** Segment-based start truncation for paths: drop whole leading
 *  `/`-segments (never a mid-segment char cut, never ASCII `...`)
 *  behind a single `…`, e.g. `…/write_demo.txt`. Returns the longest
 *  segment suffix for which [fits] holds; if even the last segment
 *  alone does not fit, returns `…/<last segment>` (the caller clips).
 *  Paths without a `/` are returned unchanged. */
internal fun segmentStartTruncate(path: String, fits: (String) -> Boolean): String {
    val segments = path.split('/').filter { it.isNotEmpty() }
    var result = path
    val needsCut = !fits(path) && segments.size >= 2
    if (needsCut) {
        result = "…/" + segments.last()
        var found = false
        for (start in 1 until segments.size) {
            val candidate = "…/" + segments.subList(start, segments.size).joinToString("/")
            if (!found && fits(candidate)) {
                result = candidate
                found = true
            }
        }
    }
    return result
}

/** Segment-based start truncation with an extension-preserving fallback:
 *  when the last segment alone cannot fit (even `…/name` overflows),
 *  middle-truncate that filename via [middleTruncate] so the extension
 *  stays visible; otherwise keep [segmentStartTruncate] behavior. */
internal fun segmentStartTruncateKeepingExtension(
    path: String,
    fits: (String) -> Boolean,
): String {
    val segmented = segmentStartTruncate(path, fits)
    var result = segmented
    if (!fits(segmented)) {
        val hasDirs = path.contains('/')
        val last = path.substringAfterLast('/')
        val extensionLen = last.lastIndexOf('.').takeIf { it > 0 && it < last.length - 1 }
            ?.let { last.length - it } ?: 0
        val minChars = if (extensionLen > 0) extensionLen + 2 else MIDDLE_TRUNCATE_MIN_CHARS
        if (last.length > minChars) {
            val prefix = if (hasDirs) "…/" else ""
            result = bestExtensionFit(segmented, last, prefix, minChars, fits)
        }
    }
    return result
}

/** Largest `prefix + middleTruncate(last, n)` (n in minChars..last.length-1)
 *  that still fits, binary-searched; [segmented] when none fits. */
private fun bestExtensionFit(
    segmented: String,
    last: String,
    prefix: String,
    minChars: Int,
    fits: (String) -> Boolean,
): String {
    var low = minChars
    var high = last.length - 1
    var best = segmented
    while (low <= high) {
        val mid = (low + high) / 2
        val candidate = prefix + middleTruncate(last, mid)
        if (fits(candidate)) {
            best = candidate
            low = mid + 1
        } else {
            high = mid - 1
        }
    }
    return best
}

/** Strips a leading workspace root (plus separator) for display. */
internal fun String.withoutWorkspaceRoot(root: String): String {
    val prefix = root.trimEnd('/')
    val result = when {
        root.isBlank() -> this
        prefix.isEmpty() -> this
        startsWith("$prefix/") -> removePrefix("$prefix/")
        this == prefix -> ""
        else -> this
    }
    return result
}
