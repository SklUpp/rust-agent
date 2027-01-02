@file:Suppress("TooManyFunctions")

package dev.aragent.core.ui

import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

private const val UTF8_TWO_BYTE_MIN = 0x80
private const val UTF8_THREE_BYTE_MIN = 0x800
private const val UTF8_SURROGATE_MIN = 0xD800
private const val UTF8_SURROGATE_MAX = 0xDFFF
private const val UTF8_THREE_BYTE_LEN = 3
private const val UTF8_SURROGATE_BYTE_LEN = 4

/**
 * Foreground-only palette for [SyntaxHighlighter]. Callers resolve every
 * colour from the active theme (Material colour roles, [AragentStripeColors]
 * diff tokens, or [LocalToolSyntaxColors]) and pass them in; this file holds
 * no colour literals so AMOLED and light themes stay legible.
 *
 * [keyword], [string], [comment] and [number] are the 3-4 monochrome shades
 * used for syntax tokens. [diffAdded] and [diffRemoved] are the theme's
 * green/red diff colours and take precedence over syntax colours on
 * unified-diff `+`/`-` lines.
 */
@Immutable
data class SyntaxPalette(
    val keyword: Color,
    val string: Color,
    val comment: Color,
    val number: Color,
    val diffAdded: Color,
    val diffRemoved: Color,
)

internal enum class SyntaxLanguage {
    Kotlin,
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Json,
    Yaml,
    Toml,
    Bash,
    Sql,
    Html,
    Xml,
    Css,
    C,
    Cpp,
    Go,
    Java,
    PlainText,
}

internal enum class SyntaxTokenKind {
    Keyword,
    String,
    Comment,
    Number,
    DiffAdded,
    DiffRemoved,
}

internal data class SyntaxSpan(val start: Int, val end: Int, val kind: SyntaxTokenKind)

internal data class SyntaxCacheKey(
    val language: SyntaxLanguage,
    val codeHash: Int,
    val codeLength: Int,
    val diffLines: Boolean,
    val nativeAlias: String,
)

/**
 * Async monochrome foreground syntax highlighter.
 *
 * [highlight] tokenizes on [Dispatchers.Default] and renders an
 * [AnnotatedString] using the supplied [SyntaxPalette]. Letting the caller
 * inject the palette keeps colours theme-driven and lets the LRU cache hold
 * palette-independent token spans keyed by language and content hash.
 *
 * Texts above [MAX_LINES] lines or [MAX_BYTES] UTF-8 bytes render plain
 * (no spans) to bound background work on very large outputs; a trailing
 * newline does not add a line. Unknown language hints also render plain.
 * Guaranteed-plain inputs return without dispatching to a background
 * dispatcher, so callers pay no coroutine hop.
 */
object SyntaxHighlighter {
    /** Maximum line count (inclusive) that is tokenized; larger texts stay plain. */
    const val MAX_LINES = 500

    /** Maximum UTF-8 byte count (inclusive) that is tokenized; larger texts stay plain. */
    const val MAX_BYTES = 64 * 1024

    internal const val CACHE_CAPACITY = 64

    /**
     * Tokenizer consulted before the legacy scanner. Defaults to
     * [TreeSitterTokenizer]; tests substitute fakes. A null or empty
     * result (native lib absent, unknown alias, invalid spans) silently
     * falls back to [LegacySyntaxScanner].
     */
    internal var syntaxTokenizer: SyntaxTokenizer = TreeSitterTokenizer

    /**
     * Highlights [code] on [Dispatchers.Default] with [palette].
     *
     * [language] accepts fence aliases, extensions and filenames. When
     * [diffLines] is true (or the hint names a diff/patch), lines starting
     * with `+`/`-` are painted with [SyntaxPalette.diffAdded] /
     * [SyntaxPalette.diffRemoved] as single spans and are not tokenized, so
     * diff colours dominate; context lines are tokenized normally.
     */
    suspend fun highlight(
        code: String,
        language: String,
        palette: SyntaxPalette,
        diffLines: Boolean = false,
    ): AnnotatedString = if (isPlainInput(code, language, diffLines)) {
        AnnotatedString(code)
    } else {
        withContext(Dispatchers.Default) {
            highlightSync(code, language, palette, diffLines)
        }
    }

    /** True when [highlight] returns plain text without dispatching a
     *  coroutine: empty input, over [MAX_LINES]/[MAX_BYTES], or an unknown
     *  language outside diff mode. Exposed internally for tests. */
    internal fun isPlainInput(
        code: String,
        language: String,
        diffLines: Boolean = false,
    ): Boolean {
        if (code.isEmpty() || exceedsLimit(code)) return true
        val effectiveDiff = diffLines || isDiffHint(language)
        return resolveLanguage(language) == SyntaxLanguage.PlainText && !effectiveDiff
    }

    /** Synchronous core of [highlight]; callers own the thread choice. */
    internal fun highlightSync(
        code: String,
        language: String,
        palette: SyntaxPalette,
        diffLines: Boolean = false,
    ): AnnotatedString {
        val spans = if (code.isEmpty() || exceedsLimit(code)) {
            emptyList()
        } else {
            tokensFor(code, language, diffLines)
        }
        return if (spans.isEmpty()) AnnotatedString(code) else applySpans(code, spans, palette)
    }

    /** Cached tokenization for [highlight]; exposed internally for tests. */
    internal fun tokensFor(
        code: String,
        language: String,
        diffLines: Boolean = false,
    ): List<SyntaxSpan> {
        val resolved = resolveLanguage(language)
        val effectiveDiff = diffLines || isDiffHint(language)
        val eligible = code.isNotEmpty() && !exceedsLimit(code)
        val supported = resolved != SyntaxLanguage.PlainText || effectiveDiff
        if (!eligible || !supported) return emptyList()
        val key = SyntaxCacheKey(
            resolved,
            code.hashCode(),
            code.length,
            effectiveDiff,
            nativeAlias(resolved, language),
        )
        return tokenCache.get(key, code) ?: run {
            val spans = tokenizeResolved(code, resolved, effectiveDiff, language)
            tokenCache.put(key, code, spans)
            spans
        }
    }

    /** Uncached tokenization with the same rules as [highlight]. */
    internal fun tokenize(
        code: String,
        language: String,
        diffLines: Boolean = false,
    ): List<SyntaxSpan> {
        val resolved = resolveLanguage(language)
        return tokenizeResolved(code, resolved, diffLines || isDiffHint(language), language)
    }

    /** Resolves a fence hint, extension or filename to a supported language. */
    internal fun resolveLanguage(hint: String): SyntaxLanguage =
        LegacySyntaxScanner.resolveLanguage(hint)
}

/**
 * Slices this annotated text into one [AnnotatedString] per `'\n'`-delimited
 * line, rebasing each span onto the line's local offsets. A trailing `'\n'`
 * does not add an empty final line (mirrors `splitVerbatimLines` on the
 * String side); interior empty lines are kept. Empty input yields no lines.
 */
fun AnnotatedString.splitLines(): List<AnnotatedString> {
    if (isEmpty()) return emptyList()
    val lines = ArrayList<AnnotatedString>()
    var start = 0
    while (start < length) {
        val newline = indexOf('\n', start)
        val end = if (newline < 0) length else newline
        lines += sliceLine(start, end)
        start = if (newline < 0) length else newline + 1
        if (newline >= 0 && start == length) break
    }
    return lines
}

/** One line `[start, end)` with spans clipped to the line and rebased;
 *  zero-width intersections (empty lines) carry no spans. */
private fun AnnotatedString.sliceLine(start: Int, end: Int): AnnotatedString {
    if (start == end) return AnnotatedString("")
    return buildAnnotatedString {
        append(substring(start, end))
        for (range in spanStyles) {
            val clippedStart = maxOf(range.start, start) - start
            val clippedEnd = minOf(range.end, end) - start
            if (clippedStart < clippedEnd) {
                addStyle(range.item, clippedStart, clippedEnd)
            }
        }
    }
}

internal class SyntaxTokenCache(private val maxEntries: Int) {
    private data class Entry(val code: String, val spans: List<SyntaxSpan>)

    private val entries = object : LinkedHashMap<SyntaxCacheKey, Entry>(
        CACHE_INITIAL_CAPACITY,
        CACHE_LOAD_FACTOR,
        true,
    ) {
        override fun removeEldestEntry(
            eldest: MutableMap.MutableEntry<SyntaxCacheKey, Entry>?,
        ): Boolean = size > maxEntries
    }

    @Synchronized
    fun get(key: SyntaxCacheKey, code: String): List<SyntaxSpan>? {
        val entry = entries[key] ?: return null
        return if (entry.code == code) entry.spans else null
    }

    @Synchronized
    fun put(key: SyntaxCacheKey, code: String, spans: List<SyntaxSpan>) {
        entries[key] = Entry(code, spans)
    }
}

private const val CACHE_INITIAL_CAPACITY = 16
private const val CACHE_LOAD_FACTOR = 0.75f

private val tokenCache = SyntaxTokenCache(SyntaxHighlighter.CACHE_CAPACITY)

internal fun normalizeHint(hint: String): String =
    hint.trim().lowercase()
        .substringAfterLast('.')
        .substringBefore(' ')
        .substringBefore(':')
        .trim()

private fun isDiffHint(hint: String): Boolean = normalizeHint(hint) in DIFF_HINTS

/** Max UTF-8 bytes per UTF-16 unit (BMP) — lengths at or below
 *  `MAX_BYTES / this` are provably inside the byte limit with no
 *  encoding pass on the caller thread. */
private const val MAX_UTF8_BYTES_PER_UTF16_UNIT = 3

private fun exceedsByteLimit(code: String): Boolean =
    code.length > SyntaxHighlighter.MAX_BYTES ||
        (code.length * MAX_UTF8_BYTES_PER_UTF16_UNIT > SyntaxHighlighter.MAX_BYTES &&
            utf8ByteCountExceeds(code, SyntaxHighlighter.MAX_BYTES))

/** Allocation-free equivalent of `code.toByteArray(Charsets.UTF_8).size > limit`,
 *  including the one-byte `?` replacement for unpaired surrogates. */
private fun utf8ByteCountExceeds(code: String, limit: Int): Boolean {
    var bytes = 0
    var index = 0
    val length = code.length
    while (index < length) {
        val ch = code[index]
        val unit = ch.code
        val step: Int
        val add: Int
        when {
            unit < UTF8_TWO_BYTE_MIN -> {
                step = 1
                add = 1
            }
            unit < UTF8_THREE_BYTE_MIN -> {
                step = 1
                add = 2
            }
            ch.isHighSurrogate() && index + 1 < length && code[index + 1].isLowSurrogate() -> {
                step = 2
                add = UTF8_SURROGATE_BYTE_LEN
            }
            unit in UTF8_SURROGATE_MIN..UTF8_SURROGATE_MAX -> {
                step = 1
                add = 1
            }
            else -> {
                step = 1
                add = UTF8_THREE_BYTE_LEN
            }
        }
        bytes += add
        if (bytes > limit) return true
        index += step
    }
    return false
}

private fun lineCount(code: String): Int {
    val newlines = code.count { it == '\n' }
    return if (code.endsWith('\n')) newlines else newlines + 1
}

private fun exceedsLimit(code: String): Boolean =
    exceedsByteLimit(code) || lineCount(code) > SyntaxHighlighter.MAX_LINES

/**
 * Chains the tree-sitter tokenizer in front of the legacy scanner: a
 * usable native result wins, anything else (lib absent, empty payload,
 * invalid spans) keeps the legacy output. Diff lines are overlaid here
 * so `+`/`-` lines dominate whichever tokenizer produced the base spans;
 * base spans intersecting a diff line are clipped away from it.
 */
private fun tokenizeResolved(
    code: String,
    language: SyntaxLanguage,
    diffLines: Boolean,
    hint: String,
): List<SyntaxSpan> {
    val eligible = code.isNotEmpty() && (language != SyntaxLanguage.PlainText || diffLines)
    if (!eligible) return emptyList()
    val fromNative = try {
        SyntaxHighlighter.syntaxTokenizer.tokenize(code, language, hint)
    } catch (_: Throwable) {
        null
    }
    val base = if (!fromNative.isNullOrEmpty()) {
        fromNative
    } else {
        LegacySyntaxScanner.tokenize(code, language)
    }
    return if (diffLines) applyDiffOverlay(code, base) else base
}

/** Paints whole `+`/`-` lines with the diff colours and clips any base
 *  span that reaches into those lines. */
private fun applyDiffOverlay(
    code: String,
    base: List<SyntaxSpan>,
): List<SyntaxSpan> {
    val diffSpans = diffLineSpans(code)
    if (diffSpans.isEmpty()) return base
    val kept = ArrayList<SyntaxSpan>()
    for (span in base) {
        var segments = listOf(span.start to span.end)
        for (diff in diffSpans) {
            segments = subtractDiffSpan(segments, diff)
            if (segments.isEmpty()) break
        }
        for ((start, end) in segments) {
            if (end > start) kept += SyntaxSpan(start, end, span.kind)
        }
    }
    return (kept + diffSpans).sortedBy { it.start }
}

/** Whole-line spans for lines starting with `+` or `-`, in file order. */
private fun diffLineSpans(code: String): List<SyntaxSpan> {
    val diffSpans = ArrayList<SyntaxSpan>()
    var lineStart = 0
    while (lineStart < code.length) {
        val newline = code.indexOf('\n', lineStart)
        val lineEnd = if (newline < 0) code.length else newline
        if (lineEnd > lineStart) {
            when (code[lineStart]) {
                '+' -> diffSpans += SyntaxSpan(lineStart, lineEnd, SyntaxTokenKind.DiffAdded)
                '-' -> diffSpans += SyntaxSpan(lineStart, lineEnd, SyntaxTokenKind.DiffRemoved)
            }
        }
        lineStart = lineEnd + 1
    }
    return diffSpans
}

/** [segments] with the [diff] line range cut out of every segment. */
private fun subtractDiffSpan(
    segments: List<Pair<Int, Int>>,
    diff: SyntaxSpan,
): List<Pair<Int, Int>> {
    val remaining = ArrayList<Pair<Int, Int>>()
    for ((start, end) in segments) {
        if (end <= diff.start || start >= diff.end) {
            remaining += start to end
        } else {
            if (start < diff.start) remaining += start to diff.start
            if (end > diff.end) remaining += diff.end to end
        }
    }
    return remaining
}

private fun applySpans(
    code: String,
    spans: List<SyntaxSpan>,
    palette: SyntaxPalette,
): AnnotatedString = buildAnnotatedString {
    var cursor = 0
    for (span in spans) {
        cursor = appendSpan(code, span, cursor, palette)
    }
    if (cursor < code.length) append(code, cursor, code.length)
}

private fun AnnotatedString.Builder.appendSpan(
    code: String,
    span: SyntaxSpan,
    cursor: Int,
    palette: SyntaxPalette,
): Int {
    val start = span.start.coerceAtLeast(cursor)
    val end = span.end.coerceAtMost(code.length)
    val valid = span.end > cursor && span.start < code.length && end > start
    if (valid) {
        if (start > cursor) append(code, cursor, start)
        // Keywords: SemiBold at full strength.
        val weight = if (span.kind == SyntaxTokenKind.Keyword) FontWeight.SemiBold else null
        withStyle(SpanStyle(color = colorFor(span.kind, palette), fontWeight = weight)) {
            append(code, start, end)
        }
    }
    return if (valid) end else cursor
}

private fun colorFor(kind: SyntaxTokenKind, palette: SyntaxPalette): Color = when (kind) {
    SyntaxTokenKind.Keyword -> palette.keyword
    SyntaxTokenKind.String -> palette.string
    SyntaxTokenKind.Comment -> palette.comment
    SyntaxTokenKind.Number -> palette.number
    SyntaxTokenKind.DiffAdded -> palette.diffAdded
    SyntaxTokenKind.DiffRemoved -> palette.diffRemoved
}
