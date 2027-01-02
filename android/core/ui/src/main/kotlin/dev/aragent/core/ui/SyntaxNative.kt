package dev.aragent.core.ui

// Wire kind ids emitted by the native side (`KIND_*` in aragent-highlight).
private const val KIND_KEYWORD = 0
private const val KIND_STRING = 1
private const val KIND_COMMENT = 2
private const val KIND_NUMBER = 3
private const val DECIMAL_RADIX = 10

private const val UTF8_TWO_BYTE_MIN = 0x80
private const val UTF8_THREE_BYTE_MIN = 0x800
private const val UTF8_SURROGATE_MIN = 0xD800
private const val UTF8_SURROGATE_MAX = 0xDFFF
private const val UTF8_FOUR_BYTE_MIN = 0x10000
private const val UTF8_TWO_BYTE_LEN = 2
private const val UTF8_THREE_BYTE_LEN = 3
private const val UTF8_FOUR_BYTE_LEN = 4

/**
 * A tokenizer that may replace the legacy scanner per call. Returns null
 * (or an empty list) to keep the legacy result; implementations must never
 * throw into [SyntaxHighlighter], which also guards the call.
 */
internal interface SyntaxTokenizer {
    fun tokenize(
        code: String,
        language: SyntaxLanguage,
        hint: String,
    ): List<SyntaxSpan>?
}

/**
 * Bridges to `libaragent_highlight.so` (embedded tree-sitter). The library
 * is loaded at most once: any failure (absent `.so`, wrong ABI, security
 * manager) sticks and [TreeSitterTokenizer] stays on the legacy path for
 * the process lifetime, so a broken native build degrades silently instead
 * of failing every render.
 */
internal object SyntaxNative {
    @Volatile
    private var loadAttempted = false

    @Volatile
    private var available = false

    internal fun isAvailable(): Boolean {
        if (!loadAttempted) {
            synchronized(this) {
                if (!loadAttempted) {
                    available = try {
                        System.loadLibrary("aragent_highlight")
                        true
                    } catch (_: Throwable) {
                        false
                    }
                    loadAttempted = true
                }
            }
        }
        return available
    }

    /**
     * Returns compact JSON `[[startByte,endByte,kindInt],...]` with UTF-8
     * byte offsets and kind ids 0=keyword, 1=string, 2=comment, 3=number,
     * or an empty string on any native failure.
     */
    external fun nativeHighlight(
        code: String,
        alias: String,
    ): String
}

/** [SyntaxTokenizer] backed by [SyntaxNative]; null means "use legacy". */
internal object TreeSitterTokenizer : SyntaxTokenizer {
    override fun tokenize(
        code: String,
        language: SyntaxLanguage,
        hint: String,
    ): List<SyntaxSpan>? {
        if (code.isEmpty() || language == SyntaxLanguage.PlainText || !SyntaxNative.isAvailable()) {
            return null
        }
        val payload = try {
            SyntaxNative.nativeHighlight(code, nativeAlias(language, hint))
        } catch (_: Throwable) {
            null
        }
        return if (payload.isNullOrEmpty()) null else parseNativeSpans(payload, code)
    }
}

private val languageAliases: Map<SyntaxLanguage, String> = mapOf(
    SyntaxLanguage.Kotlin to "kotlin",
    SyntaxLanguage.Rust to "rust",
    SyntaxLanguage.Python to "python",
    SyntaxLanguage.JavaScript to "javascript",
    SyntaxLanguage.TypeScript to "typescript",
    SyntaxLanguage.Json to "json",
    SyntaxLanguage.Yaml to "yaml",
    SyntaxLanguage.Toml to "toml",
    SyntaxLanguage.Bash to "bash",
    SyntaxLanguage.Sql to "sql",
    SyntaxLanguage.Html to "html",
    SyntaxLanguage.Xml to "xml",
    SyntaxLanguage.Css to "css",
    SyntaxLanguage.C to "c",
    SyntaxLanguage.Cpp to "cpp",
    SyntaxLanguage.Go to "go",
    SyntaxLanguage.Java to "java",
    SyntaxLanguage.PlainText to "",
)

/**
 * Canonical tree-sitter alias for [language]. The raw hint only matters
 * for `tsx`, which Kotlin folds into [SyntaxLanguage.TypeScript] but the
 * native side parses with the TSX grammar.
 */
internal fun nativeAlias(
    language: SyntaxLanguage,
    hint: String,
): String =
    if (normalizeHint(hint) == "tsx") "tsx" else languageAliases.getValue(language)

/**
 * Parses and validates a native payload against [code]: strictly the
 * `[[s,e,k],...]` shape, kind ids 0..3, non-decreasing non-overlapping
 * spans, and byte offsets landing exactly on UTF-8 character boundaries.
 * Any deviation returns null so the legacy scanner wins. Byte offsets are
 * converted to Kotlin Char (UTF-16) indices, surrogate pairs counting as
 * one code point. Unpaired surrogates count one byte here; the JNI string
 * transcoding does not reproduce that layout, so native spans for such
 * input fail boundary validation and the legacy scanner wins.
 */
internal fun parseNativeSpans(
    payload: String,
    code: String,
): List<SyntaxSpan>? {
    val triples = parseSpanTriples(payload)
    return triples?.let { spansForTriples(it, utf8ByteToCharIndex(code)) }
}

private fun spansForTriples(
    triples: List<Triple<Int, Int, Int>>,
    byteToChar: Map<Int, Int>,
): List<SyntaxSpan>? {
    val spans = ArrayList<SyntaxSpan>(triples.size)
    var previousEndByte = 0
    for (triple in triples) {
        val span = tripleToSpan(triple, byteToChar, previousEndByte) ?: return null
        spans += span
        previousEndByte = triple.second
    }
    return spans
}

/** One validated span, or null when the triple is out of range, overlaps
 *  the previous span, or lands off a UTF-8 boundary. */
private fun tripleToSpan(
    triple: Triple<Int, Int, Int>,
    byteToChar: Map<Int, Int>,
    previousEndByte: Int,
): SyntaxSpan? {
    val start = byteToChar[triple.first]
    val end = byteToChar[triple.second]
    val validKind = triple.third in KIND_KEYWORD..KIND_NUMBER
    val validOrder = triple.second > triple.first && triple.first >= previousEndByte
    if (!validKind || !validOrder) return null
    return if (start != null && end != null && end > start) {
        SyntaxSpan(start, end, kindForId(triple.third))
    } else {
        null
    }
}

private fun kindForId(kindInt: Int): SyntaxTokenKind = when (kindInt) {
    KIND_KEYWORD -> SyntaxTokenKind.Keyword
    KIND_STRING -> SyntaxTokenKind.String
    KIND_COMMENT -> SyntaxTokenKind.Comment
    else -> SyntaxTokenKind.Number
}

/** Maps every UTF-8 byte offset that starts a code point (plus the final
 *  total) to its UTF-16 Char index in [code]. */
private fun utf8ByteToCharIndex(code: String): Map<Int, Int> {
    val index = HashMap<Int, Int>()
    var byteOffset = 0
    var charIndex = 0
    while (charIndex < code.length) {
        index[byteOffset] = charIndex
        val codePoint = code.codePointAt(charIndex)
        byteOffset += utf8ByteLength(codePoint)
        charIndex += Character.charCount(codePoint)
    }
    index[byteOffset] = code.length
    return index
}

private fun utf8ByteLength(codePoint: Int): Int = when {
    codePoint < UTF8_TWO_BYTE_MIN -> 1
    codePoint < UTF8_THREE_BYTE_MIN -> UTF8_TWO_BYTE_LEN
    codePoint in UTF8_SURROGATE_MIN..UTF8_SURROGATE_MAX -> 1
    codePoint < UTF8_FOUR_BYTE_MIN -> UTF8_THREE_BYTE_LEN
    else -> UTF8_FOUR_BYTE_LEN
}

/** Strict little parser for `[[s,e,k],...]`; no JSON library is linked
 *  into this module and the native side emits exactly this shape. */
private fun parseSpanTriples(payload: String): List<Triple<Int, Int, Int>>? =
    SpanTripleParser(payload).parse()

private class SpanTripleParser(private val payload: String) {
    private var index = 0

    fun parse(): List<Triple<Int, Int, Int>>? {
        val triples = if (expect('[')) parseTriples() else null
        return triples?.takeIf { atEnd() }
    }

    private fun parseTriples(): List<Triple<Int, Int, Int>>? {
        val triples = ArrayList<Triple<Int, Int, Int>>()
        var finished = expect(']')
        var valid = true
        while (!finished && valid) {
            val triple = parseTriple()
            if (triple == null) {
                valid = false
            } else {
                triples += triple
                finished = expect(']')
                valid = finished || expect(',')
            }
        }
        return if (valid) triples else null
    }

    // Early returns are the natural shape for a sequential token reader.
    @Suppress("ReturnCount")
    private fun parseTriple(): Triple<Int, Int, Int>? {
        if (!expect('[')) return null
        val start = parseInt() ?: return null
        if (!expect(',')) return null
        val end = parseInt() ?: return null
        if (!expect(',')) return null
        val kind = parseInt() ?: return null
        return if (expect(']')) Triple(start, end, kind) else null
    }

    private fun parseInt(): Int? {
        skipWhitespace()
        var value = 0L
        var digits = 0
        while (index < payload.length && payload[index].isDigit()) {
            value = value * DECIMAL_RADIX + (payload[index] - '0')
            if (value > Int.MAX_VALUE) return null
            index++
            digits++
        }
        return if (digits == 0) null else value.toInt()
    }

    private fun expect(ch: Char): Boolean {
        skipWhitespace()
        val matched = index < payload.length && payload[index] == ch
        if (matched) index++
        return matched
    }

    private fun atEnd(): Boolean {
        skipWhitespace()
        return index == payload.length
    }

    private fun skipWhitespace() {
        while (index < payload.length && payload[index].isWhitespace()) index++
    }
}
