package dev.aragent.core.ui

import androidx.compose.ui.text.AnnotatedString

/*
 * Parsing dominates markdown rendering: a long transcript row costs tens of
 * milliseconds to parse and microseconds to lay out. Bounded caches keep that
 * work from repeating when lazy rows are recycled and when a streaming message
 * grows token by token. Each is capped by entry count and retained characters,
 * so a long session cannot grow them without limit.
 */
private const val MAX_CACHED_PARSE_ENTRIES = 64
private const val MAX_CACHED_PARSE_CHARS = 256 * 1024
private const val MAX_STREAM_SNAPSHOTS = 8
private const val MAX_STREAM_SNAPSHOT_CHARS = 256 * 1024
private const val MAX_CACHED_INLINE_ENTRIES = 256
private const val MAX_CACHED_INLINE_CHARS = 64 * 1024

/** Texts up to this length parse synchronously
 *  in composition; longer ones parse on Dispatchers.Default behind a
 *  plain-text fallback (see MarkdownText). */
internal const val MAX_SYNC_MARKDOWN_CHARS = 8 * 1024

/** Access-ordered LRU bounded by entry count and the weight of its keys. */
private class BoundedMarkdownCache<K : Any, V : Any>(
    private val maxEntries: Int,
    private val maxCharacters: Int,
) {
    private class Entry<V>(val value: V, val weight: Int)

    private val entries = LinkedHashMap<K, Entry<V>>(16, 0.75f, true)
    private var characters = 0

    @Synchronized
    fun get(key: K): V? = entries[key]?.value

    @Synchronized
    fun put(key: K, weight: Int, value: V) {
        if (weight > maxCharacters) return
        val previous = entries.put(key, Entry(value, weight))
        if (previous != null) characters -= previous.weight
        characters += weight
        val iterator = entries.entries.iterator()
        while ((entries.size > maxEntries || characters > maxCharacters) && iterator.hasNext()) {
            val eldest = iterator.next()
            characters -= eldest.value.weight
            iterator.remove()
        }
    }
}

/**
 * Blocks parsed up to [stableLength], a blank line outside a code fence.
 * Appending after that line cannot change them, so a streamed message only
 * needs to re-parse the block that is still being written.
 */
private class StableMarkdownPrefix(
    val text: String,
    val stableLength: Int,
    val stableBlocks: List<MarkdownBlock>,
)

private class StablePrefixCache(
    private val maxEntries: Int,
    private val maxCharacters: Int,
) {
    private val entries = ArrayDeque<StableMarkdownPrefix>()
    private var characters = 0

    @Synchronized
    fun find(text: String): StableMarkdownPrefix? {
        var best: StableMarkdownPrefix? = null
        for (candidate in entries) {
            if (text.length > candidate.text.length && text.startsWith(candidate.text)) {
                val current = best
                if (current == null || candidate.text.length > current.text.length) {
                    best = candidate
                }
            }
        }
        return best
    }

    @Synchronized
    fun record(snapshot: StableMarkdownPrefix) {
        val iterator = entries.iterator()
        while (iterator.hasNext()) {
            val existing = iterator.next()
            if (snapshot.text.startsWith(existing.text)) {
                characters -= existing.text.length
                iterator.remove()
            }
        }
        entries.addLast(snapshot)
        characters += snapshot.text.length
        while ((entries.size > maxEntries || characters > maxCharacters) && entries.isNotEmpty()) {
            characters -= entries.removeFirst().text.length
        }
    }
}

private val markdownBlockCache = BoundedMarkdownCache<String, List<MarkdownBlock>>(
    maxEntries = MAX_CACHED_PARSE_ENTRIES,
    maxCharacters = MAX_CACHED_PARSE_CHARS,
)

private val inlineMarkdownCache = BoundedMarkdownCache<InlineMarkdownKey, AnnotatedString>(
    maxEntries = MAX_CACHED_INLINE_ENTRIES,
    maxCharacters = MAX_CACHED_INLINE_CHARS,
)

private val stablePrefixCache = StablePrefixCache(
    maxEntries = MAX_STREAM_SNAPSHOTS,
    maxCharacters = MAX_STREAM_SNAPSHOT_CHARS,
)

private val markdownCacheLock = Any()

private data class InlineMarkdownKey(
    val text: String,
    val codeBg: androidx.compose.ui.graphics.Color,
    val codeFg: androidx.compose.ui.graphics.Color,
    val fontWeightAdjustment: Int = 0,
    val linkColor: androidx.compose.ui.graphics.Color = androidx.compose.ui.graphics.Color.Unspecified,
)

private const val MARKDOWN_MIN_FENCE_RUN = 3

/** Fence-relevant facts about one line (mirrors [parseMarkdownBlocks]). */
private data class FenceLineScan(
    val blank: Boolean,
    val char: Char,
    val run: Int,
    val opener: Boolean,
    val blankRest: Boolean,
)

private fun scanFenceLine(input: String, start: Int, end: Int): FenceLineScan {
    val (columns, first) = fenceIndentColumns(input, start, end)
    if (first >= end) return FenceLineScan(true, '\u0000', 0, false, true)
    val tooIndented = columns > MARKDOWN_MAX_FENCE_INDENT
    val ch = input[first]
    val isFenceChar = ch == '`' || ch == '~'
    var runEnd = first
    if (isFenceChar) {
        while (runEnd < end && input[runEnd] == ch) runEnd++
    }
    val run = runEnd - first
    var backtickInInfo = false
    var remainderBlank = true
    var p = runEnd
    while (p < end) {
        val c = input[p]
        if (ch == '`' && c == '`') backtickInInfo = true
        if (!c.isWhitespace()) remainderBlank = false
        p++
    }
    val opener = !tooIndented && isFenceChar && run >= MARKDOWN_MIN_FENCE_RUN && !backtickInInfo
    return FenceLineScan(false, ch, run, opener, remainderBlank)
}

/**
 * Index just after the last blank line outside a code fence at or after [from].
 * [parseMarkdownBlocks] is stateless across such a line (paragraphs are
 * flushed, tables/quotes/lists end), so text before and after it parses
 * independently and the results can be concatenated.
 */
private fun stableBoundary(input: String, from: Int): Int {
    var index = from
    var lastBoundary = from
    var inFence = false
    var fenceChar = '`'
    var fenceLength = 0
    while (index <= input.length) {
        var lineEnd = index
        while (lineEnd < input.length && input[lineEnd] != '\n' && input[lineEnd] != '\r') {
            lineEnd++
        }
        val hasBreak = lineEnd < input.length
        val breakLength = if (hasBreak && input[lineEnd] == '\r' &&
            lineEnd + 1 < input.length && input[lineEnd + 1] == '\n'
        ) {
            2
        } else {
            1
        }
        val fence = scanFenceLine(input, index, lineEnd)
        val fenceMarker = if (!inFence) {
            fence.opener
        } else {
            fence.opener && fence.char == fenceChar &&
                fence.run >= fenceLength && fence.blankRest
        }
        if (fenceMarker) {
            if (!inFence) {
                inFence = true
                fenceChar = fence.char
                fenceLength = fence.run
            } else {
                inFence = false
            }
        } else if (!inFence && fence.blank && hasBreak) {
            lastBoundary = lineEnd + breakLength
        }
        if (!hasBreak) break
        index = lineEnd + breakLength
    }
    return lastBoundary
}

internal fun parseMarkdownBlocksCached(input: String): List<MarkdownBlock> {
    if (input.isEmpty()) return emptyList()
    markdownBlockCache.get(input)?.let { return it }
    // Compute outside the lock (caches lock per-method;
    // duplicate compute under race is harmless, blocking is not).
    val (blocks, cacheable) = computeMarkdownBlocks(input)
    synchronized(markdownCacheLock) {
        markdownBlockCache.get(input)?.let { return it }
        if (cacheable) {
            markdownBlockCache.put(input, input.length, blocks)
        }
    }
    return blocks
}

/** Blocks for [input] + whether full result may enter exact-text cache. */
private fun computeMarkdownBlocks(input: String): Pair<List<MarkdownBlock>, Boolean> {
    val stable = stablePrefixCache.find(input)
    val result = if (stable != null) {
        val boundary = stableBoundary(input, stable.stableLength)
        val prefixBlocks = if (boundary > stable.stableLength) {
            stable.stableBlocks + parseMarkdownBlocks(
                input.substring(stable.stableLength, boundary),
            )
        } else {
            stable.stableBlocks
        }
        val tail = parseMarkdownBlocks(input.substring(boundary))
        stablePrefixCache.record(StableMarkdownPrefix(input, boundary, prefixBlocks))
        val blocks = if (tail.isEmpty()) prefixBlocks else prefixBlocks + tail
        blocks to (boundary == input.length)
    } else {
        val boundary = stableBoundary(input, 0)
        if (boundary == 0) {
            val blocks = parseMarkdownBlocks(input)
            stablePrefixCache.record(StableMarkdownPrefix(input, 0, emptyList()))
            blocks to true
        } else {
            val prefixBlocks = parseMarkdownBlocks(input.substring(0, boundary))
            val tail = parseMarkdownBlocks(input.substring(boundary))
            val blocks = if (tail.isEmpty()) prefixBlocks else prefixBlocks + tail
            stablePrefixCache.record(StableMarkdownPrefix(input, boundary, prefixBlocks))
            blocks to true
        }
    }
    return result
}

internal fun renderInlineMarkdownCached(
    text: String,
    codeBg: androidx.compose.ui.graphics.Color,
    codeFg: androidx.compose.ui.graphics.Color,
    fontWeightAdjustment: Int = 0,
    linkColor: androidx.compose.ui.graphics.Color = androidx.compose.ui.graphics.Color.Unspecified,
): AnnotatedString {
    val key = InlineMarkdownKey(text, codeBg, codeFg, fontWeightAdjustment, linkColor)
    inlineMarkdownCache.get(key)?.let { return it }
    val rendered = renderInlineMarkdown(text, codeBg, codeFg, fontWeightAdjustment, linkColor)
    inlineMarkdownCache.put(key, text.length, rendered)
    return rendered
}
