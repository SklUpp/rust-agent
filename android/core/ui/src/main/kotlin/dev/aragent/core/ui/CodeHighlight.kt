@file:Suppress("TooManyFunctions")

package dev.aragent.core.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle

/**
 * Four-colour syntax palette for [CodeHighlight]. Callers pass colours
 * derived from the active `ColorScheme` (e.g. keyword = primary, string =
 * tertiary, comment = onSurfaceVariant, number = secondary) so AMOLED,
 * Graphite and Light themes all stay legible; [CodeHighlight.DefaultPalette]
 * holds the PR-D accent defaults for standalone callers/tests.
 */
data class CodeHighlightPalette(
    val keyword: Color,
    val string: Color,
    val comment: Color,
    val number: Color,
)

internal enum class CodeTokenKind { Keyword, String, Comment, Number }

internal data class CodeToken(val start: Int, val end: Int, val kind: CodeTokenKind)

internal enum class CodeLanguage {
    Kotlin,
    Java,
    Rust,
    Python,
    TypeScript,
    JavaScript,
    Go,
    Json,
    Xml,
    Css,
    Shell,
    Sql,
    C,
    Generic,
}

/**
 * Pure (Compose-independent apart from span types) 4-colour highlighting
 * for code cards. Only a small keyword/string/comment/number tokenizer —
 * no parser, no allocations beyond the span list.
 */
object CodeHighlight {
    /** Inline-preview highlighting cap: longer/taller code renders plain. */
    const val MAX_CODE_CHARS = 4096
    const val MAX_CODE_LINES = 15

    /** PR-D accent defaults: focus blue, diff green, neutral grey, warning yellow. */
    val DefaultPalette: CodeHighlightPalette = CodeHighlightPalette(
        keyword = Color(KEYWORD_COLOR),
        string = Color(STRING_COLOR),
        comment = Color(COMMENT_COLOR),
        number = Color(NUMBER_COLOR),
    )

    /**
     * Highlight [code] for a fence language/extension hint. Returns plain
     * [AnnotatedString] for blank input or code over the 4 KiB / 15-line
     * inline preview cap; tokenization is cached in a bounded 32-entry LRU
     * keyed by (language, hashCode, length) and computed outside Compose.
     */
    fun highlight(
        code: String,
        language: String = "",
        palette: CodeHighlightPalette = DefaultPalette,
    ): AnnotatedString {
        if (code.isEmpty() || exceedsPreviewCap(code)) return AnnotatedString(code)
        val tokens = tokensFor(code, resolveLanguage(language))
        return applyTokens(code, tokens, palette)
    }

    /** Convenience overload for callers holding four theme colours directly. */
    @Suppress("LongParameterList")
    fun highlight(
        code: String,
        language: String,
        keyword: Color,
        string: Color,
        comment: Color,
        number: Color,
    ): AnnotatedString =
        highlight(code, language, CodeHighlightPalette(keyword, string, comment, number))

    internal fun resolveLanguage(hint: String): CodeLanguage {
        val token = hint.trim().lowercase()
            .substringAfterLast('.')
            .substringBefore(' ')
            .substringBefore(':')
        return languageAliases[token] ?: CodeLanguage.Generic
    }

    internal fun tokenize(code: String, language: CodeLanguage): List<CodeToken> =
        tokenizeCode(code, language)
}

private const val TRIPLE_SINGLE_QUOTE = "'''"
private const val CACHE_MAX_ENTRIES = 32
private const val CACHE_INITIAL_CAPACITY = 16
private const val CACHE_LOAD_FACTOR = 0.75f
private const val KEYWORD_COLOR = 0xFF8AB4F8L
private const val STRING_COLOR = 0xFF89D281L
private const val COMMENT_COLOR = 0xFF8A8F98L
private const val NUMBER_COLOR = 0xFFE4C00FL
private const val TRIPLE_QUOTE = "\"\"\""
private const val XML_COMMENT_OPEN = "<!--"
private const val XML_COMMENT_CLOSE = "-->"
private const val XML_CDATA_OPEN = "<![CDATA["
private const val XML_CDATA_CLOSE = "]]>"
private const val XML_NAME_PUNCT = "_:-."

private val languageAliases: Map<String, CodeLanguage> = mapOf(
    "kotlin" to CodeLanguage.Kotlin,
    "kt" to CodeLanguage.Kotlin,
    "kts" to CodeLanguage.Kotlin,
    "java" to CodeLanguage.Java,
    "rust" to CodeLanguage.Rust,
    "rs" to CodeLanguage.Rust,
    "python" to CodeLanguage.Python,
    "py" to CodeLanguage.Python,
    "python3" to CodeLanguage.Python,
    "typescript" to CodeLanguage.TypeScript,
    "ts" to CodeLanguage.TypeScript,
    "tsx" to CodeLanguage.TypeScript,
    "javascript" to CodeLanguage.JavaScript,
    "js" to CodeLanguage.JavaScript,
    "jsx" to CodeLanguage.JavaScript,
    "mjs" to CodeLanguage.JavaScript,
    "cjs" to CodeLanguage.JavaScript,
    "go" to CodeLanguage.Go,
    "golang" to CodeLanguage.Go,
    "json" to CodeLanguage.Json,
    "jsonc" to CodeLanguage.Json,
    "xml" to CodeLanguage.Xml,
    "html" to CodeLanguage.Xml,
    "htm" to CodeLanguage.Xml,
    "xhtml" to CodeLanguage.Xml,
    "svg" to CodeLanguage.Xml,
    "vue" to CodeLanguage.Xml,
    "css" to CodeLanguage.Css,
    "scss" to CodeLanguage.Css,
    "less" to CodeLanguage.Css,
    "sh" to CodeLanguage.Shell,
    "bash" to CodeLanguage.Shell,
    "shell" to CodeLanguage.Shell,
    "zsh" to CodeLanguage.Shell,
    "console" to CodeLanguage.Shell,
    "fish" to CodeLanguage.Shell,
    "sql" to CodeLanguage.Sql,
    "c" to CodeLanguage.C,
    "h" to CodeLanguage.C,
    "cpp" to CodeLanguage.C,
    "c++" to CodeLanguage.C,
    "cc" to CodeLanguage.C,
    "cxx" to CodeLanguage.C,
    "hpp" to CodeLanguage.C,
    "hh" to CodeLanguage.C,
    "hxx" to CodeLanguage.C,
    "objc" to CodeLanguage.C,
    "m" to CodeLanguage.C,
    "mm" to CodeLanguage.C,
)

private data class HighlightCacheKey(val language: CodeLanguage, val codeHash: Int, val codeLength: Int)

private val highlightCache =
    object : LinkedHashMap<HighlightCacheKey, List<CodeToken>>(
        CACHE_INITIAL_CAPACITY,
        CACHE_LOAD_FACTOR,
        true,
    ) {
        override fun removeEldestEntry(
            eldest: MutableMap.MutableEntry<HighlightCacheKey, List<CodeToken>>?,
        ): Boolean = size > CACHE_MAX_ENTRIES
    }

private fun tokensFor(code: String, language: CodeLanguage): List<CodeToken> {
    val key = HighlightCacheKey(language, code.hashCode(), code.length)
    val cached = synchronized(highlightCache) { highlightCache[key] }
    if (cached != null) return cached
    val tokens = tokenizeCode(code, language)
    synchronized(highlightCache) { highlightCache[key] = tokens }
    return tokens
}

private fun exceedsPreviewCap(code: String): Boolean =
    code.length > CodeHighlight.MAX_CODE_CHARS ||
        code.count { it == '\n' } >= CodeHighlight.MAX_CODE_LINES

private fun applyTokens(
    code: String,
    tokens: List<CodeToken>,
    palette: CodeHighlightPalette,
): AnnotatedString = buildAnnotatedString {
    var cursor = 0
    for (token in tokens) {
        if (token.start < cursor) continue
        if (token.start > cursor) append(code, cursor, token.start)
        withStyle(SpanStyle(color = colorFor(token.kind, palette))) {
            append(code, token.start, token.end)
        }
        cursor = token.end
    }
    if (cursor < code.length) append(code, cursor, code.length)
}

private fun colorFor(kind: CodeTokenKind, palette: CodeHighlightPalette): Color = when (kind) {
    CodeTokenKind.Keyword -> palette.keyword
    CodeTokenKind.String -> palette.string
    CodeTokenKind.Comment -> palette.comment
    CodeTokenKind.Number -> palette.number
}

private fun tokenizeCode(code: String, language: CodeLanguage): List<CodeToken> {
    val tokens = ArrayList<CodeToken>()
    if (language == CodeLanguage.Xml) {
        scanXml(code, tokens)
    } else {
        val spec = languageSpecs.getValue(language)
        var index = 0
        while (index < code.length) {
            val next = scanOneToken(code, index, spec, language, tokens)
            index = if (next > index) next else index + 1
        }
    }
    return tokens
}

private fun scanOneToken(
    code: String,
    start: Int,
    spec: LanguageSpec,
    language: CodeLanguage,
    tokens: MutableList<CodeToken>,
): Int {
    val block = spec.blockComment
    return when {
        block != null && code.startsWith(block.first, start) -> {
            val stop = scanDelimited(code, start, block.first.length, block.second)
            tokens += CodeToken(start, stop, CodeTokenKind.Comment)
            stop
        }
        spec.lineComments.any { lineCommentMatches(code, start, it) } -> {
            val stop = code.indexOf('\n', start).let { if (it < 0) code.length else it }
            tokens += CodeToken(start, stop, CodeTokenKind.Comment)
            stop
        }
        spec.tripleQuotes && code.startsWith(TRIPLE_QUOTE, start) -> {
            val stop = scanDelimited(code, start, TRIPLE_QUOTE.length, TRIPLE_QUOTE)
            tokens += CodeToken(start, stop, CodeTokenKind.String)
            stop
        }
        spec.tripleQuotes && language == CodeLanguage.Python &&
            code.startsWith(TRIPLE_SINGLE_QUOTE, start) -> {
            val stop = scanDelimited(code, start, TRIPLE_SINGLE_QUOTE.length, TRIPLE_SINGLE_QUOTE)
            tokens += CodeToken(start, stop, CodeTokenKind.String)
            stop
        }
        else -> scanLiteralOrWord(code, start, spec, language, tokens)
    }
}

private fun scanLiteralOrWord(
    code: String,
    start: Int,
    spec: LanguageSpec,
    language: CodeLanguage,
    tokens: MutableList<CodeToken>,
): Int {
    val ch = code[start]
    val rustLifetime = language == CodeLanguage.Rust && ch == '\'' && isRustLifetime(code, start)
    return when {
        ch in spec.quoteChars && !rustLifetime -> {
            val stop = scanString(code, start, ch, allowNewline = ch == '`')
            tokens += CodeToken(start, stop, CodeTokenKind.String)
            stop
        }
        isNumberStart(code, start) -> {
            val stop = scanNumber(code, start)
            tokens += CodeToken(start, stop, CodeTokenKind.Number)
            stop
        }
        spec.isIdentStart(ch) -> scanWord(code, start, spec, tokens)
        else -> start + 1
    }
}

private fun scanWord(
    code: String,
    start: Int,
    spec: LanguageSpec,
    tokens: MutableList<CodeToken>,
): Int {
    var end = start + 1
    while (end < code.length && spec.isIdentPart(code[end])) end++
    val word = code.substring(start, end)
    val key = if (spec.caseInsensitiveKeywords) word.lowercase() else word
    if (key in spec.keywords) tokens += CodeToken(start, end, CodeTokenKind.Keyword)
    return end
}

private fun lineCommentMatches(code: String, start: Int, marker: String): Boolean =
    code.startsWith(marker, start) &&
        (marker != "#" || start == 0 ||
            (!isDefaultIdentPart(code[start - 1]) && code[start - 1] != '$' && code[start - 1] != '{'))

private fun scanDelimited(code: String, start: Int, openLength: Int, close: String): Int {
    val end = code.indexOf(close, start + openLength)
    return if (end < 0) code.length else end + close.length
}

private fun scanString(code: String, start: Int, quote: Char, allowNewline: Boolean): Int {
    var index = start + 1
    var result = code.length
    var done = false
    while (index < code.length && !done) {
        val ch = code[index]
        when {
            ch == '\\' -> index += 2
            ch == quote -> {
                result = index + 1
                done = true
            }
            ch == '\n' && !allowNewline -> {
                result = index
                done = true
            }
            else -> index++
        }
    }
    return result
}

private fun isNumberStart(code: String, start: Int): Boolean {
    val ch = code[start]
    val digitStart = ch.isDigit() ||
        (ch == '.' && start + 1 < code.length && code[start + 1].isDigit())
    return digitStart && (start == 0 || !isDefaultIdentPart(code[start - 1]))
}

private fun scanNumber(code: String, start: Int): Int {
    var index = if (code[start] == '.') start + 1 else start
    var scanning = true
    while (index < code.length && scanning) {
        val ch = code[index]
        val fractionDot = ch == '.' && index + 1 < code.length && code[index + 1].isDigit()
        scanning = ch.isLetterOrDigit() || ch == '_' || fractionDot
        if (scanning) index++
    }
    return index
}

private fun isRustLifetime(code: String, start: Int): Boolean {
    val next = code.getOrNull(start + 1) ?: return false
    val after = code.getOrNull(start + 2)
    return (next.isLetter() || next == '_') && after != '\''
}

private fun scanXml(code: String, tokens: MutableList<CodeToken>) {
    var index = 0
    while (index < code.length) {
        val next = scanXmlAt(code, index, tokens)
        index = if (next > index) next else index + 1
    }
}

private fun scanXmlAt(code: String, start: Int, tokens: MutableList<CodeToken>): Int = when {
    code.startsWith(XML_COMMENT_OPEN, start) -> {
        val stop = scanDelimited(code, start, XML_COMMENT_OPEN.length, XML_COMMENT_CLOSE)
        tokens += CodeToken(start, stop, CodeTokenKind.Comment)
        stop
    }
    code.startsWith(XML_CDATA_OPEN, start) -> {
        val stop = scanDelimited(code, start, XML_CDATA_OPEN.length, XML_CDATA_CLOSE)
        tokens += CodeToken(start, stop, CodeTokenKind.String)
        stop
    }
    code[start] == '"' || code[start] == '\'' -> {
        val stop = scanString(code, start, code[start], allowNewline = false)
        tokens += CodeToken(start, stop, CodeTokenKind.String)
        stop
    }
    code[start] == '<' -> {
        val next = scanXmlTagName(code, start, tokens)
        if (next > start) next else start + 1
    }
    else -> start + 1
}

private fun scanXmlTagName(code: String, start: Int, tokens: MutableList<CodeToken>): Int {
    var index = start + 1
    val marker = code.getOrNull(index)
    if (marker == '/' || marker == '?' || marker == '!') index++
    val nameStart = index
    while (index < code.length && isXmlNameChar(code[index])) index++
    if (index == nameStart) return start
    tokens += CodeToken(nameStart, index, CodeTokenKind.Keyword)
    return index
}

private fun isXmlNameChar(ch: Char): Boolean = ch.isLetterOrDigit() || ch in XML_NAME_PUNCT

private fun isDefaultIdentStart(ch: Char): Boolean = ch.isLetter() || ch == '_'
private fun isDefaultIdentPart(ch: Char): Boolean = ch.isLetterOrDigit() || ch == '_'
private fun isCssIdentStart(ch: Char): Boolean = ch.isLetter() || ch == '_' || ch == '-' || ch == '@'
private fun isCssIdentPart(ch: Char): Boolean =
    ch.isLetterOrDigit() || ch == '_' || ch == '-' || ch == '@'
private fun isJsIdentStart(ch: Char): Boolean = ch.isLetter() || ch == '_' || ch == '$'
private fun isJsIdentPart(ch: Char): Boolean = ch.isLetterOrDigit() || ch == '_' || ch == '$'

@Suppress("LongParameterList")
private class LanguageSpec(
    val keywords: Set<String>,
    val lineComments: List<String> = listOf("//"),
    val blockComment: Pair<String, String>? = "/*" to "*/",
    val quoteChars: String = "\"'",
    val tripleQuotes: Boolean = false,
    val caseInsensitiveKeywords: Boolean = false,
    val identStart: (Char) -> Boolean = ::isDefaultIdentStart,
    val identPart: (Char) -> Boolean = ::isDefaultIdentPart,
) {
    fun isIdentStart(ch: Char): Boolean = identStart(ch)
    fun isIdentPart(ch: Char): Boolean = identPart(ch)
}

private fun words(text: String): Set<String> =
    text.trim().split(Regex("""\s+""")).filterTo(HashSet()) { it.isNotEmpty() }

private val languageSpecs: Map<CodeLanguage, LanguageSpec> = buildMap {
    put(
        CodeLanguage.Kotlin,
        LanguageSpec(
            keywords = words(
                """
                package import class interface object fun val var if else when for while do return
                break continue in is as try catch finally throw null true false this super override
                private public internal protected open abstract sealed data enum companion suspend
                inline lateinit by where out vararg const operator infix tailrec external annotation
                typealias
                """,
            ),
            tripleQuotes = true,
        ),
    )
    put(
        CodeLanguage.Java,
        LanguageSpec(
            keywords = words(
                """
                package import class interface enum extends implements public private protected
                static final abstract synchronized volatile transient native void int long short byte
                char double float boolean if else for while do switch case default return break
                continue new try catch finally throw throws this super null true false instanceof
                record sealed permits var
                """,
            ),
        ),
    )
    put(
        CodeLanguage.Rust,
        LanguageSpec(
            keywords = words(
                """
                as async await break const continue crate dyn else enum extern false fn for if
                impl in let loop match mod move mut pub ref return self Self static struct super
                trait true type unsafe use where while
                """,
            ),
        ),
    )
    put(
        CodeLanguage.Python,
        LanguageSpec(
            keywords = words(
                """
                False None True and as assert async await break class continue def del elif else
                except finally for from global if import in is lambda nonlocal not or pass raise
                return try while with yield
                """,
            ),
            lineComments = listOf("#"),
            blockComment = null,
            tripleQuotes = true,
        ),
    )
    put(
        CodeLanguage.TypeScript,
        LanguageSpec(
            keywords = words(
                """
                async await break case catch class const continue debugger default delete do else
                export extends finally for function if import in instanceof let new of return static
                super switch this throw try typeof var void while with yield null true false undefined
                interface type enum implements namespace declare abstract public private protected
                readonly as from keyof infer never unknown any string number boolean object symbol
                bigint
                """,
            ),
            quoteChars = "\"'`",
            identStart = ::isJsIdentStart,
            identPart = ::isJsIdentPart,
        ),
    )
    put(
        CodeLanguage.JavaScript,
        LanguageSpec(
            keywords = words(
                """
                async await break case catch class const continue debugger default delete do else
                export extends finally for function if import in instanceof let new of return static
                super switch this throw try typeof var void while with yield null true false undefined
                """,
            ),
            quoteChars = "\"'`",
            identStart = ::isJsIdentStart,
            identPart = ::isJsIdentPart,
        ),
    )
    put(
        CodeLanguage.Go,
        LanguageSpec(
            keywords = words(
                """
                break case chan const continue default defer else fallthrough for func go goto if
                import interface map package range return select struct switch type var nil true
                false iota make new len cap append copy delete panic recover
                """,
            ),
            quoteChars = "\"'`",
        ),
    )
    put(
        CodeLanguage.Json,
        LanguageSpec(
            keywords = words("true false null"),
            lineComments = emptyList(),
            blockComment = null,
            quoteChars = "\"",
        ),
    )
    put(
        CodeLanguage.Css,
        LanguageSpec(
            keywords = words(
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
            quoteChars = "\"'",
            caseInsensitiveKeywords = true,
            identStart = ::isCssIdentStart,
            identPart = ::isCssIdentPart,
        ),
    )
    put(
        CodeLanguage.Shell,
        LanguageSpec(
            keywords = words(
                """
                if then else elif fi for while until do done case esac in function select time
                coproc return break continue exit export local readonly declare typeset unset set
                shift source alias eval exec trap
                """,
            ),
            lineComments = listOf("#"),
            blockComment = null,
            quoteChars = "\"'",
        ),
    )
    put(
        CodeLanguage.Sql,
        LanguageSpec(
            keywords = words(
                """
                select from where insert into values update set delete create table drop alter index
                view join inner left right outer on group by order having limit offset union all
                distinct as and or not null is in like between exists case when then else end primary
                key foreign references default unique check constraint begin commit rollback
                transaction with returning asc desc
                """,
            ),
            lineComments = listOf("--"),
            quoteChars = "\"'",
            caseInsensitiveKeywords = true,
        ),
    )
    put(
        CodeLanguage.C,
        LanguageSpec(
            keywords = words(
                """
                auto break case char const continue default do double else enum extern float for
                goto if inline int long register restrict return short signed sizeof static struct
                switch typedef union unsigned void volatile while bool true false nullptr class
                public private protected virtual template namespace typename using new delete try
                catch throw constexpr consteval static_assert alignas alignof
                """,
            ),
        ),
    )
    put(
        CodeLanguage.Generic,
        LanguageSpec(
            keywords = words("true false null"),
            lineComments = listOf("//", "#"),
        ),
    )
    put(
        CodeLanguage.Xml,
        LanguageSpec(
            keywords = emptySet(),
            lineComments = emptyList(),
            blockComment = null,
            quoteChars = "\"'",
        ),
    )
}
