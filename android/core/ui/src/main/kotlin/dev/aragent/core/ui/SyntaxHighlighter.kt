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
        val key = SyntaxCacheKey(resolved, code.hashCode(), code.length, effectiveDiff)
        return tokenCache.get(key, code) ?: run {
            val spans = tokenizeResolved(code, resolved, effectiveDiff)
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
        return tokenizeResolved(code, resolved, diffLines || isDiffHint(language))
    }

    /** Resolves a fence hint, extension or filename to a supported language. */
    internal fun resolveLanguage(hint: String): SyntaxLanguage =
        languageAliases[normalizeHint(hint)] ?: SyntaxLanguage.PlainText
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
private const val XML_NAME_PUNCT = "_:-."
private const val TRIPLE_DOUBLE = "\"\"\""
private const val TRIPLE_SINGLE = "'''"

private val tokenCache = SyntaxTokenCache(SyntaxHighlighter.CACHE_CAPACITY)

private val DEFAULT_QUOTES: Set<Char> = setOf('"', '\'')
private val WHITESPACE = Regex("""\s+""")
private val DIFF_HINTS: Set<String> = setOf("diff", "patch")

private val C_BLOCK_COMMENT = Delimited("/*", "*/", SyntaxTokenKind.Comment)
private val XML_COMMENT = Delimited("<!--", "-->", SyntaxTokenKind.Comment)
private val XML_CDATA = Delimited("<![CDATA[", "]]>", SyntaxTokenKind.String)
private val TRIPLE_DOUBLE_STRING = Delimited(TRIPLE_DOUBLE, TRIPLE_DOUBLE, SyntaxTokenKind.String)
private val TRIPLE_SINGLE_STRING = Delimited(TRIPLE_SINGLE, TRIPLE_SINGLE, SyntaxTokenKind.String)

private data class Delimited(val open: String, val close: String, val kind: SyntaxTokenKind)

private data class QuoteConfig(
    val chars: Set<Char> = DEFAULT_QUOTES,
    val tripleDoubleQuotes: Boolean = false,
    val tripleSingleQuotes: Boolean = false,
    val rustLifetimes: Boolean = false,
)

private enum class IdentStyle { Default, JavaScript, Css }

private data class LanguageSpec(
    val keywords: Set<String> = emptySet(),
    val lineComments: List<String> = listOf("//"),
    val blockComment: Delimited? = C_BLOCK_COMMENT,
    val quotes: QuoteConfig = QuoteConfig(),
    val ident: IdentStyle = IdentStyle.Default,
    val caseInsensitiveKeywords: Boolean = false,
    val markup: Boolean = false,
)

private fun normalizeHint(hint: String): String =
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

private fun tokenizeResolved(
    code: String,
    language: SyntaxLanguage,
    diffLines: Boolean,
): List<SyntaxSpan> {
    val eligible = code.isNotEmpty() && (language != SyntaxLanguage.PlainText || diffLines)
    if (!eligible) return emptyList()
    val spec = languageSpecs.getValue(language)
    val spans = ArrayList<SyntaxSpan>()
    if (diffLines) {
        tokenizeDiffLines(code, spec, spans)
    } else {
        tokenizeRange(code, 0, code.length, spec, spans)
    }
    return spans
}

private fun tokenizeDiffLines(
    code: String,
    spec: LanguageSpec,
    out: MutableList<SyntaxSpan>,
) {
    var lineStart = 0
    while (lineStart < code.length) {
        val newline = code.indexOf('\n', lineStart)
        val lineEnd = if (newline < 0) code.length else newline
        if (lineEnd > lineStart) {
            when (code[lineStart]) {
                '+' -> out += SyntaxSpan(lineStart, lineEnd, SyntaxTokenKind.DiffAdded)
                '-' -> out += SyntaxSpan(lineStart, lineEnd, SyntaxTokenKind.DiffRemoved)
                else -> tokenizeRange(code, lineStart, lineEnd, spec, out)
            }
        }
        lineStart = lineEnd + 1
    }
}

private fun tokenizeRange(
    code: String,
    start: Int,
    end: Int,
    spec: LanguageSpec,
    out: MutableList<SyntaxSpan>,
) {
    var index = start
    while (index < end) {
        val next = scanStep(code, index, end, spec, out)
        index = if (next > index) next.coerceAtMost(end) else index + 1
    }
}

private fun scanStep(
    code: String,
    start: Int,
    end: Int,
    spec: LanguageSpec,
    out: MutableList<SyntaxSpan>,
): Int {
    val block = spec.blockComment
    val lineComment = spec.lineComments.any { matchesLineComment(code, start, end, it) }
    val triple = tripleQuoteDelimiter(code, start, end, spec.quotes)
    return when {
        spec.markup -> scanMarkupStep(code, start, end, out)
        block != null && startsWithAt(code, start, end, block.open) ->
            emitDelimited(code, start, end, block, out)
        lineComment -> emitLineComment(code, start, end, out)
        triple != null -> emitDelimited(code, start, end, triple, out)
        isStringStart(code, start, end, spec.quotes) ->
            emitString(code, start, end, code[start], out)
        isNumberStart(code, start, end) -> emitNumber(code, start, end, out)
        isIdentStart(code[start], spec.ident) -> emitWord(code, start, end, spec, out)
        else -> start + 1
    }
}

private fun scanMarkupStep(
    code: String,
    start: Int,
    end: Int,
    out: MutableList<SyntaxSpan>,
): Int {
    val ch = code[start]
    return when {
        startsWithAt(code, start, end, XML_COMMENT.open) -> emitDelimited(code, start, end, XML_COMMENT, out)
        startsWithAt(code, start, end, XML_CDATA.open) -> emitDelimited(code, start, end, XML_CDATA, out)
        ch == '"' || ch == '\'' -> emitString(code, start, end, ch, out)
        ch == '<' -> scanMarkupTag(code, start, end, out)
        else -> start + 1
    }
}

private fun scanMarkupTag(
    code: String,
    start: Int,
    end: Int,
    out: MutableList<SyntaxSpan>,
): Int {
    var index = start + 1
    if (index < end && isMarkupPrefix(code[index])) index++
    val nameStart = index
    while (index < end && isXmlNameChar(code[index])) index++
    if (index > nameStart) out += SyntaxSpan(nameStart, index, SyntaxTokenKind.Keyword)
    return index
}

private fun tripleQuoteDelimiter(
    code: String,
    start: Int,
    end: Int,
    quotes: QuoteConfig,
): Delimited? = when {
    quotes.tripleDoubleQuotes && startsWithAt(code, start, end, TRIPLE_DOUBLE) -> TRIPLE_DOUBLE_STRING
    quotes.tripleSingleQuotes && startsWithAt(code, start, end, TRIPLE_SINGLE) -> TRIPLE_SINGLE_STRING
    else -> null
}

private fun isStringStart(
    code: String,
    start: Int,
    end: Int,
    quotes: QuoteConfig,
): Boolean {
    val ch = code[start]
    if (ch !in quotes.chars) return false
    return !(quotes.rustLifetimes && ch == '\'' && isRustLifetime(code, start, end))
}

private fun isRustLifetime(code: String, start: Int, end: Int): Boolean {
    val nextIsIdentStart = start + 1 < end &&
        (code[start + 1].isLetter() || code[start + 1] == '_')
    // `'a` at the very end of the segment/line: no closing quote can
    // follow, so it is a lifetime, not a char-literal start.
    val atEndOrNotCharLiteral =
        start + 2 >= end || code[start + 2] != '\''
    return nextIsIdentStart && atEndOrNotCharLiteral
}

private fun emitDelimited(
    code: String,
    start: Int,
    end: Int,
    delimited: Delimited,
    out: MutableList<SyntaxSpan>,
): Int {
    val from = start + delimited.open.length
    val stop = scanDelimited(code, from, end, delimited.close)
    out += SyntaxSpan(start, stop, delimited.kind)
    return stop
}

private fun emitLineComment(
    code: String,
    start: Int,
    end: Int,
    out: MutableList<SyntaxSpan>,
): Int {
    val newline = code.indexOf('\n', start)
    val stop = if (newline < 0 || newline > end) end else newline
    out += SyntaxSpan(start, stop, SyntaxTokenKind.Comment)
    return stop
}

private fun emitString(
    code: String,
    start: Int,
    end: Int,
    quote: Char,
    out: MutableList<SyntaxSpan>,
): Int {
    val stop = scanString(code, start, end, quote)
    out += SyntaxSpan(start, stop, SyntaxTokenKind.String)
    return stop
}

private fun emitNumber(
    code: String,
    start: Int,
    end: Int,
    out: MutableList<SyntaxSpan>,
): Int {
    val stop = scanNumber(code, start, end)
    out += SyntaxSpan(start, stop, SyntaxTokenKind.Number)
    return stop
}

private fun emitWord(
    code: String,
    start: Int,
    end: Int,
    spec: LanguageSpec,
    out: MutableList<SyntaxSpan>,
): Int {
    var index = start + 1
    while (index < end && isIdentPart(code[index], spec.ident)) index++
    val word = code.substring(start, index)
    val key = if (spec.caseInsensitiveKeywords) word.lowercase() else word
    if (key in spec.keywords) out += SyntaxSpan(start, index, SyntaxTokenKind.Keyword)
    return index
}

private fun scanDelimited(code: String, from: Int, end: Int, close: String): Int {
    val closeIndex = code.indexOf(close, from)
    return if (closeIndex < 0 || closeIndex + close.length > end) end else closeIndex + close.length
}

private fun scanString(code: String, start: Int, end: Int, quote: Char): Int {
    var index = start + 1
    var result = end
    var done = false
    while (index < end && !done) {
        val ch = code[index]
        when {
            ch == '\\' -> index += 2
            ch == quote -> {
                result = (index + 1).coerceAtMost(end)
                done = true
            }
            ch == '\n' && quote != '`' -> {
                result = index
                done = true
            }
            else -> index++
        }
    }
    return result
}

private fun isNumberStart(code: String, start: Int, end: Int): Boolean =
    code[start].isDigit() ||
        (code[start] == '.' && start + 1 < end && code[start + 1].isDigit())

private fun scanNumber(code: String, start: Int, end: Int): Int {
    var index = if (code[start] == '.') start + 1 else start
    while (index < end) {
        val ch = code[index]
        val fractionDot = ch == '.' && index + 1 < end && code[index + 1].isDigit()
        if (!(ch.isLetterOrDigit() || ch == '_' || fractionDot)) break
        index++
    }
    return index
}

private fun startsWithAt(code: String, start: Int, end: Int, prefix: String): Boolean =
    start + prefix.length <= end && code.startsWith(prefix, start)

private fun matchesLineComment(code: String, start: Int, end: Int, marker: String): Boolean {
    if (!startsWithAt(code, start, end, marker)) return false
    return marker != "#" || isHashCommentStart(code, start)
}

private fun isHashCommentStart(code: String, start: Int): Boolean {
    if (start == 0) return true
    val previous = code[start - 1]
    return previous != '$' && previous != '{' && !isIdentPart(previous, IdentStyle.Default)
}

private fun isXmlNameChar(ch: Char): Boolean = ch.isLetterOrDigit() || ch in XML_NAME_PUNCT

private fun isMarkupPrefix(ch: Char): Boolean = ch == '/' || ch == '?' || ch == '!'

private fun isIdentStart(ch: Char, style: IdentStyle): Boolean = when (style) {
    IdentStyle.Default -> ch.isLetter() || ch == '_'
    IdentStyle.JavaScript -> ch.isLetter() || ch == '_' || ch == '$'
    IdentStyle.Css -> ch.isLetter() || ch == '_' || ch == '-' || ch == '@'
}

private fun isIdentPart(ch: Char, style: IdentStyle): Boolean = when (style) {
    IdentStyle.Default -> ch.isLetterOrDigit() || ch == '_'
    IdentStyle.JavaScript -> ch.isLetterOrDigit() || ch == '_' || ch == '$'
    IdentStyle.Css -> ch.isLetterOrDigit() || ch == '_' || ch == '-' || ch == '@'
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

private fun keywords(text: String): Set<String> =
    text.trim().split(WHITESPACE).filterTo(HashSet()) { it.isNotEmpty() }

private val languageAliases: Map<String, SyntaxLanguage> = mapOf(
    "kotlin" to SyntaxLanguage.Kotlin,
    "kt" to SyntaxLanguage.Kotlin,
    "kts" to SyntaxLanguage.Kotlin,
    "rust" to SyntaxLanguage.Rust,
    "rs" to SyntaxLanguage.Rust,
    "python" to SyntaxLanguage.Python,
    "py" to SyntaxLanguage.Python,
    "python3" to SyntaxLanguage.Python,
    "javascript" to SyntaxLanguage.JavaScript,
    "js" to SyntaxLanguage.JavaScript,
    "jsx" to SyntaxLanguage.JavaScript,
    "mjs" to SyntaxLanguage.JavaScript,
    "cjs" to SyntaxLanguage.JavaScript,
    "typescript" to SyntaxLanguage.TypeScript,
    "ts" to SyntaxLanguage.TypeScript,
    "tsx" to SyntaxLanguage.TypeScript,
    "json" to SyntaxLanguage.Json,
    "jsonc" to SyntaxLanguage.Json,
    "yaml" to SyntaxLanguage.Yaml,
    "yml" to SyntaxLanguage.Yaml,
    "toml" to SyntaxLanguage.Toml,
    "bash" to SyntaxLanguage.Bash,
    "sh" to SyntaxLanguage.Bash,
    "shell" to SyntaxLanguage.Bash,
    "zsh" to SyntaxLanguage.Bash,
    "console" to SyntaxLanguage.Bash,
    "sql" to SyntaxLanguage.Sql,
    "html" to SyntaxLanguage.Html,
    "htm" to SyntaxLanguage.Html,
    "xhtml" to SyntaxLanguage.Html,
    "svg" to SyntaxLanguage.Html,
    "vue" to SyntaxLanguage.Html,
    "xml" to SyntaxLanguage.Xml,
    "css" to SyntaxLanguage.Css,
    "scss" to SyntaxLanguage.Css,
    "less" to SyntaxLanguage.Css,
    "c" to SyntaxLanguage.C,
    "h" to SyntaxLanguage.C,
    "cpp" to SyntaxLanguage.Cpp,
    "c++" to SyntaxLanguage.Cpp,
    "cc" to SyntaxLanguage.Cpp,
    "cxx" to SyntaxLanguage.Cpp,
    "hpp" to SyntaxLanguage.Cpp,
    "hh" to SyntaxLanguage.Cpp,
    "hxx" to SyntaxLanguage.Cpp,
    "go" to SyntaxLanguage.Go,
    "golang" to SyntaxLanguage.Go,
    "java" to SyntaxLanguage.Java,
)

private val languageSpecs: Map<SyntaxLanguage, LanguageSpec> = mapOf(
    SyntaxLanguage.Kotlin to LanguageSpec(
        keywords = keywords(
            """
            package import class interface object fun val var if else when for while do return
            break continue in is as try catch finally throw null true false this super override
            private public internal protected open abstract sealed data enum companion suspend
            inline lateinit by where out vararg const operator infix tailrec external annotation
            typealias
            """,
        ),
        quotes = QuoteConfig(tripleDoubleQuotes = true),
    ),
    SyntaxLanguage.Rust to LanguageSpec(
        keywords = keywords(
            """
            as async await break const continue crate dyn else enum extern false fn for if impl in
            let loop match mod move mut pub ref return self Self static struct super trait true
            type unsafe use where while
            """,
        ),
        quotes = QuoteConfig(rustLifetimes = true),
    ),
    SyntaxLanguage.Python to LanguageSpec(
        keywords = keywords(
            """
            False None True and as assert async await break class continue def del elif else
            except finally for from global if import in is lambda nonlocal not or pass raise
            return try while with yield
            """,
        ),
        lineComments = listOf("#"),
        blockComment = null,
        quotes = QuoteConfig(tripleDoubleQuotes = true, tripleSingleQuotes = true),
    ),
    SyntaxLanguage.JavaScript to LanguageSpec(
        keywords = keywords(
            """
            async await break case catch class const continue debugger default delete do else
            export extends finally for function if import in instanceof let new of return static
            super switch this throw try typeof var void while with yield null true false undefined
            """,
        ),
        quotes = QuoteConfig(chars = setOf('"', '\'', '`')),
        ident = IdentStyle.JavaScript,
    ),
    SyntaxLanguage.TypeScript to LanguageSpec(
        keywords = keywords(
            """
            async await break case catch class const continue debugger default delete do else
            export extends finally for function if import in instanceof let new of return static
            super switch this throw try typeof var void while with yield null true false undefined
            interface type enum implements namespace declare abstract public private protected
            readonly as from keyof infer never unknown any string number boolean object symbol
            bigint satisfies override
            """,
        ),
        quotes = QuoteConfig(chars = setOf('"', '\'', '`')),
        ident = IdentStyle.JavaScript,
    ),
    SyntaxLanguage.Json to LanguageSpec(
        keywords = keywords("true false null"),
        lineComments = emptyList(),
        blockComment = null,
        quotes = QuoteConfig(chars = setOf('"')),
    ),
    SyntaxLanguage.Yaml to LanguageSpec(
        keywords = keywords("true false null yes no on off"),
        lineComments = listOf("#"),
        blockComment = null,
        caseInsensitiveKeywords = true,
    ),
    SyntaxLanguage.Toml to LanguageSpec(
        keywords = keywords("true false inf nan"),
        lineComments = listOf("#"),
        blockComment = null,
    ),
    SyntaxLanguage.Bash to LanguageSpec(
        keywords = keywords(
            """
            if then else elif fi for while until do done case esac in function select time
            coproc return break continue exit export local readonly declare typeset unset set shift
            source alias eval exec trap
            """,
        ),
        lineComments = listOf("#"),
        blockComment = null,
    ),
    SyntaxLanguage.Sql to LanguageSpec(
        keywords = keywords(
            """
            select from where insert into values update set delete create table drop alter index
            view join inner left right outer on group by order having limit offset union all
            distinct as and or not null is in like between exists case when then else end primary
            key foreign references default unique check constraint begin commit rollback
            transaction with returning asc desc
            """,
        ),
        lineComments = listOf("--"),
        blockComment = C_BLOCK_COMMENT,
        caseInsensitiveKeywords = true,
    ),
    SyntaxLanguage.Html to LanguageSpec(
        lineComments = emptyList(),
        blockComment = null,
        quotes = QuoteConfig(chars = emptySet()),
        markup = true,
    ),
    SyntaxLanguage.Xml to LanguageSpec(
        lineComments = emptyList(),
        blockComment = null,
        quotes = QuoteConfig(chars = emptySet()),
        markup = true,
    ),
    SyntaxLanguage.Css to LanguageSpec(
        keywords = keywords(
            """
            @media @import @keyframes @font-face @supports @charset @namespace @page @layer
            @container @scope media import keyframes font-face supports charset namespace page
            layer container scope color background display position margin padding border width
            height min-width max-width min-height max-height font font-size font-weight
            font-family line-height text-align flex flex-direction justify-content align-items
            gap grid opacity overflow cursor z-index
            """,
        ),
        lineComments = emptyList(),
        blockComment = C_BLOCK_COMMENT,
        ident = IdentStyle.Css,
        caseInsensitiveKeywords = true,
    ),
    SyntaxLanguage.C to LanguageSpec(
        keywords = keywords(
            """
            auto break case char const continue default do double else enum extern float for
            goto if inline int long register restrict return short signed sizeof static struct
            switch typedef union unsigned void volatile while bool true false nullptr
            """,
        ),
    ),
    SyntaxLanguage.Cpp to LanguageSpec(
        keywords = keywords(
            """
            auto break case char const continue default do double else enum extern float for
            goto if inline int long register restrict return short signed sizeof static struct
            switch typedef union unsigned void volatile while bool true false nullptr class
            public private protected virtual template namespace typename using new delete try
            catch throw constexpr consteval constinit static_assert alignas alignof noexcept
            override final friend operator explicit mutable export
            """,
        ),
    ),
    SyntaxLanguage.Go to LanguageSpec(
        keywords = keywords(
            """
            break case chan const continue default defer else fallthrough for func go goto if
            import interface map package range return select struct switch type var nil true
            false iota make new len cap append copy delete panic recover
            """,
        ),
        quotes = QuoteConfig(chars = setOf('"', '\'', '`')),
    ),
    SyntaxLanguage.Java to LanguageSpec(
        keywords = keywords(
            """
            package import class interface enum extends implements public private protected
            static final abstract synchronized volatile transient native void int long short byte
            char double float boolean if else for while do switch case default return break
            continue new try catch finally throw throws this super null true false instanceof
            record sealed permits var
            """,
        ),
        quotes = QuoteConfig(tripleDoubleQuotes = true),
    ),
    SyntaxLanguage.PlainText to LanguageSpec(
        lineComments = emptyList(),
        blockComment = null,
        quotes = QuoteConfig(chars = emptySet()),
    ),
)
