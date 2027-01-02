package dev.aragent.core.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class SyntaxHighlighterTest {

    private val palette = SyntaxPalette(
        keyword = Color(0xFF101010),
        string = Color(0xFF202020),
        comment = Color(0xFF303030),
        number = Color(0xFF404040),
        diffAdded = Color(0xFF005500),
        diffRemoved = Color(0xFF550000),
    )

    private data class Sample(val hint: String, val code: String, val kinds: Set<SyntaxTokenKind>)

    private fun paletteColor(kind: SyntaxTokenKind): Color = when (kind) {
        SyntaxTokenKind.Keyword -> palette.keyword
        SyntaxTokenKind.String -> palette.string
        SyntaxTokenKind.Comment -> palette.comment
        SyntaxTokenKind.Number -> palette.number
        SyntaxTokenKind.DiffAdded -> palette.diffAdded
        SyntaxTokenKind.DiffRemoved -> palette.diffRemoved
    }

    private val samples = listOf(
        Sample(
            "kotlin",
            "fun main() {\n    val n = 42\n    val s = \"hi\" // note\n}",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment, SyntaxTokenKind.Number),
        ),
        Sample(
            "rust",
            "fn main<'a>() {\n    let n: &'a str = 42;\n    let s = \"hi\"; // note\n}",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment, SyntaxTokenKind.Number),
        ),
        Sample(
            "python",
            "def f():\n    n = 42\n    s = \"hi\" # note\n",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment, SyntaxTokenKind.Number),
        ),
        Sample(
            "javascript",
            "const n = 42; let s = \"hi\"; // note",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment, SyntaxTokenKind.Number),
        ),
        Sample(
            "typescript",
            "interface A { n: number }\nconst s: string = \"hi\" + 42 // note",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment, SyntaxTokenKind.Number),
        ),
        Sample(
            "json",
            "{\"ok\": true, \"n\": 42, \"s\": \"hi\"}",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Number),
        ),
        Sample(
            "yaml",
            "name: \"app\" # note\ncount: 42\nenabled: true",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment, SyntaxTokenKind.Number),
        ),
        Sample(
            "toml",
            "title = \"app\" # note\ncount = 42\nenabled = true",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment, SyntaxTokenKind.Number),
        ),
        Sample(
            "bash",
            "if true; then n=42; echo \"hi\"; fi # note",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment, SyntaxTokenKind.Number),
        ),
        Sample(
            "sql",
            "SELECT 42 FROM t WHERE s = 'hi'; -- note",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment, SyntaxTokenKind.Number),
        ),
        Sample(
            "html",
            "<!-- note --><div class=\"hi\" data-n=42>text</div>",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment),
        ),
        Sample(
            "xml",
            "<?xml version=\"1.0\"?><!-- note --><tag id=\"a\"/>",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment),
        ),
        Sample(
            "css",
            "/* note */ .a { margin: 42px; content: \"hi\"; color: red; }",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment, SyntaxTokenKind.Number),
        ),
        Sample(
            "c",
            "int main() {\n    int n = 42;\n    char *s = \"hi\"; // note\n}",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment, SyntaxTokenKind.Number),
        ),
        Sample(
            "cpp",
            "class A {\npublic:\n    int n = 42;\n    std::string s = \"hi\"; // note\n}",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment, SyntaxTokenKind.Number),
        ),
        Sample(
            "go",
            "func main() {\n    n := 42\n    s := \"hi\" // note\n}",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment, SyntaxTokenKind.Number),
        ),
        Sample(
            "java",
            "public class A {\n    int n = 42;\n    String s = \"hi\"; // note\n}",
            setOf(SyntaxTokenKind.Keyword, SyntaxTokenKind.String, SyntaxTokenKind.Comment, SyntaxTokenKind.Number),
        ),
    )

    @Test
    fun tokenizerEmitsExpectedSpansForEverySupportedLanguage() {
        val paletteColors = palette.allColors()
        for (sample in samples) {
            assertTrue(sample.hint, SyntaxHighlighter.resolveLanguage(sample.hint) != SyntaxLanguage.PlainText)
            val spans = SyntaxHighlighter.tokenize(sample.code, sample.hint)
            assertEquals(sample.hint, sample.kinds, spans.map { it.kind }.toSet())
            for (span in spans) {
                assertTrue(sample.hint, span.start >= 0 && span.end <= sample.code.length && span.end > span.start)
            }
            val rendered = SyntaxHighlighter.highlightSync(sample.code, sample.hint, palette)
            assertEquals(sample.hint, sample.code, rendered.text)
            val colors = rendered.spanStyles.map { it.item.color }.toSet()
            for (kind in sample.kinds) {
                assertTrue("${sample.hint} missing $kind", paletteColor(kind) in colors)
            }
            assertTrue(sample.hint, colors.all { it in paletteColors })
            assertTrue(sample.hint, rendered.spanStyles.all { it.item.background == Color.Unspecified })
        }
    }

    @Test
    fun spansAlignWithSourceAndSkipCommentsInsideStrings() {
        val code = "val url = \"https://example.com\" // tail"
        val tokens = SyntaxHighlighter.tokenize(code, "kotlin")
        val stringToken = tokens.single { it.kind == SyntaxTokenKind.String }
        assertEquals("\"https://example.com\"", code.substring(stringToken.start, stringToken.end))
        val commentToken = tokens.single { it.kind == SyntaxTokenKind.Comment }
        assertEquals("// tail", code.substring(commentToken.start, commentToken.end))
        val rendered = SyntaxHighlighter.highlightSync(code, "kotlin", palette)
        assertEquals(code, rendered.text)
        assertTrue(rendered.spanStyles.any { it.item.color == palette.keyword })
    }

    @Test
    fun keywordSpansAreSemiBold() {
        // Wave 1.2 contrast: keywords at full strength + SemiBold.
        val rendered = SyntaxHighlighter.highlightSync(
            "val url = \"https://example.com\" // tail",
            "kotlin",
            palette,
        )
        val keywordStyles = rendered.spanStyles.filter { it.item.color == palette.keyword }
        assertTrue(keywordStyles.isNotEmpty())
        assertTrue(
            keywordStyles.all {
                it.item.fontWeight == androidx.compose.ui.text.font.FontWeight.SemiBold
            },
        )
    }

    @Test
    fun rustLifetimesAreNotStrings() {
        val code = "fn f<'a>(x: &'a str) -> &'a str { x } // note"
        val tokens = SyntaxHighlighter.tokenize(code, "rust")
        assertTrue(tokens.none { it.kind == SyntaxTokenKind.String })
        assertTrue(tokens.any { it.kind == SyntaxTokenKind.Comment })
        assertTrue(tokens.any { it.kind == SyntaxTokenKind.Keyword })
    }

    @Test
    fun diffLinesKeepTheirDominantColorsAndSkipSyntaxTokens() {
        val code = "+val added = 42\n-val removed = \"x\"\n val kept = 42 // note"
        val rendered = SyntaxHighlighter.highlightSync(code, "kotlin", palette, diffLines = true)
        assertEquals(code, rendered.text)
        val addedEnd = code.indexOf('\n')
        val removedStart = addedEnd + 1
        val removedEnd = code.indexOf('\n', removedStart)
        val contextStart = removedEnd + 1

        val addedStyles = rendered.spanStyles.filter { it.start < addedEnd }
        assertEquals(1, addedStyles.size)
        assertEquals(0, addedStyles.single().start)
        assertEquals(addedEnd, addedStyles.single().end)
        assertEquals(palette.diffAdded, addedStyles.single().item.color)

        val removedStyles = rendered.spanStyles.filter { it.start < removedEnd && it.end > removedStart }
        assertEquals(1, removedStyles.size)
        assertEquals(removedStart, removedStyles.single().start)
        assertEquals(removedEnd, removedStyles.single().end)
        assertEquals(palette.diffRemoved, removedStyles.single().item.color)

        val contextStyles = rendered.spanStyles.filter { it.start >= contextStart }
        assertTrue(contextStyles.any { it.item.color == palette.keyword })
        assertTrue(contextStyles.any { it.item.color == palette.number })
        assertTrue(contextStyles.any { it.item.color == palette.comment })
        val diffColored = rendered.spanStyles.count {
            it.item.color == palette.diffAdded || it.item.color == palette.diffRemoved
        }
        assertEquals(2, diffColored)
        val diffHint = SyntaxHighlighter.highlightSync("+a\n-b", "diff", palette)
        assertEquals("+a\n-b", diffHint.text)
        assertEquals(
            setOf(palette.diffAdded, palette.diffRemoved),
            diffHint.spanStyles.map { it.item.color }.toSet(),
        )
    }

    @Test
    fun thresholdFallsBackToPlainText() {
        val atLimit = (1..SyntaxHighlighter.MAX_LINES).joinToString("\n") { "val n$it = $it" }
        val highlighted = SyntaxHighlighter.highlightSync(atLimit, "kotlin", palette)
        assertEquals(atLimit, highlighted.text)
        assertTrue(highlighted.spanStyles.isNotEmpty())

        val atLimitTrailing = (1..SyntaxHighlighter.MAX_LINES).joinToString("\n", postfix = "\n") {
            "val n$it = $it"
        }
        val trailingHighlighted = SyntaxHighlighter.highlightSync(atLimitTrailing, "kotlin", palette)
        assertEquals(atLimitTrailing, trailingHighlighted.text)
        assertTrue(trailingHighlighted.spanStyles.isNotEmpty())

        val overLimit = (1..(SyntaxHighlighter.MAX_LINES + 1)).joinToString("\n") { "val n$it = $it" }
        val plain = SyntaxHighlighter.highlightSync(overLimit, "kotlin", palette)
        assertEquals(overLimit, plain.text)
        assertTrue(plain.spanStyles.isEmpty())

        val overLimitTrailing = (1..(SyntaxHighlighter.MAX_LINES + 1))
            .joinToString("\n", postfix = "\n") { "val n$it = $it" }
        val trailingPlain = SyntaxHighlighter.highlightSync(overLimitTrailing, "kotlin", palette)
        assertEquals(overLimitTrailing, trailingPlain.text)
        assertTrue(trailingPlain.spanStyles.isEmpty())

        val prefix = "val x = 1 // "
        val atBytes = prefix + "a".repeat(SyntaxHighlighter.MAX_BYTES - prefix.length)
        assertEquals(SyntaxHighlighter.MAX_BYTES, atBytes.length)
        assertTrue(SyntaxHighlighter.highlightSync(atBytes, "kotlin", palette).spanStyles.isNotEmpty())

        val overBytes = atBytes + "a"
        val oversized = SyntaxHighlighter.highlightSync(overBytes, "kotlin", palette)
        assertEquals(overBytes, oversized.text)
        assertTrue(oversized.spanStyles.isEmpty())

        val empty = SyntaxHighlighter.highlightSync("", "kotlin", palette)
        assertEquals("", empty.text)
        assertTrue(empty.spanStyles.isEmpty())
    }

    @Test
    fun byteThresholdCountsUtf8BytesNotUtf16Length() {
        val multibyte = "// " + "я".repeat(40_000)
        assertEquals(80_003, multibyte.toByteArray(Charsets.UTF_8).size)
        val plain = SyntaxHighlighter.highlightSync(multibyte, "kotlin", palette)
        assertEquals(multibyte, plain.text)
        assertTrue(plain.spanStyles.isEmpty())

        val prefix = "val x = 1 //"
        val atLimit = prefix + "я".repeat((SyntaxHighlighter.MAX_BYTES - prefix.length) / 2)
        assertEquals(SyntaxHighlighter.MAX_BYTES, atLimit.toByteArray(Charsets.UTF_8).size)
        assertTrue(atLimit.length < SyntaxHighlighter.MAX_BYTES)
        val highlighted = SyntaxHighlighter.highlightSync(atLimit, "kotlin", palette)
        assertEquals(atLimit, highlighted.text)
        assertTrue(highlighted.spanStyles.isNotEmpty())

        val overLimit = atLimit + "a"
        assertEquals(SyntaxHighlighter.MAX_BYTES + 1, overLimit.toByteArray(Charsets.UTF_8).size)
        val plainOver = SyntaxHighlighter.highlightSync(overLimit, "kotlin", palette)
        assertEquals(overLimit, plainOver.text)
        assertTrue(plainOver.spanStyles.isEmpty())
    }

    @Test
    fun splitLinesRebasesSpansAndMatchesVerbatimLineSplitting() {
        val code = "ab\n\ncd\n"
        val red = Color(0xFFFF0000)
        val green = Color(0xFF00FF00)
        val blue = Color(0xFF0000FF)
        val annotated = buildAnnotatedString {
            append(code)
            addStyle(SpanStyle(color = red), 0, 1)
            addStyle(SpanStyle(color = green), 1, 5)
            addStyle(SpanStyle(color = blue), 4, 6)
        }
        val lines = annotated.splitLines()
        assertEquals(listOf("ab", "", "cd"), lines.map { it.text })
        val line0 = lines[0].spanStyles.map { Triple(it.start, it.end, it.item.color) }.toSet()
        assertEquals(setOf(Triple(0, 1, red), Triple(1, 2, green)), line0)
        assertTrue(lines[1].spanStyles.isEmpty())
        val line2 = lines[2].spanStyles.map { Triple(it.start, it.end, it.item.color) }.toSet()
        assertEquals(setOf(Triple(0, 1, green), Triple(0, 2, blue)), line2)
        assertTrue(AnnotatedString("").splitLines().isEmpty())
        assertEquals(listOf("x", "y"), AnnotatedString("x\ny").splitLines().map { it.text })
    }

    @Test
    fun guaranteedPlainInputsSkipBackgroundDispatch() {
        val oversized = "a".repeat(SyntaxHighlighter.MAX_BYTES + 1)
        assertTrue(SyntaxHighlighter.isPlainInput("", "kotlin"))
        assertTrue(SyntaxHighlighter.isPlainInput(oversized, "kotlin"))
        assertTrue(SyntaxHighlighter.isPlainInput("val x = 1", ""))
        assertTrue(SyntaxHighlighter.isPlainInput("val x = 1", "mermaid"))
        assertFalse(SyntaxHighlighter.isPlainInput("val x = 1 // note", "kotlin"))
        assertFalse(SyntaxHighlighter.isPlainInput("val x = 1", "diff"))
        assertFalse(SyntaxHighlighter.isPlainInput("val x = 1", "", diffLines = true))
        val plain = runBlocking { SyntaxHighlighter.highlight("val x = 1", "mermaid", palette) }
        assertEquals("val x = 1", plain.text)
        assertTrue(plain.spanStyles.isEmpty())
    }

    @Test
    fun tokenCacheHitsAndEvictsLeastRecentlyUsed() {
        val probe = "// cache-probe-7f3a\nval first = 1"
        val first = SyntaxHighlighter.tokensFor(probe, "kotlin")
        assertSame(first, SyntaxHighlighter.tokensFor(probe, "kotlin"))
        val rust = SyntaxHighlighter.tokensFor(probe, "rust")
        assertNotSame(first, rust)
        assertTrue(rust.isNotEmpty())

        val entries = (0 until SyntaxHighlighter.CACHE_CAPACITY).map { index ->
            "// lru-probe-9c21-$index\nval value$index = $index"
        }
        val cached = entries.map { SyntaxHighlighter.tokensFor(it, "kotlin") }
        assertSame(cached.first(), SyntaxHighlighter.tokensFor(entries.first(), "kotlin"))
        SyntaxHighlighter.tokensFor("// lru-probe-9c21-overflow\nval extra = 99", "kotlin")
        assertSame(cached.first(), SyntaxHighlighter.tokensFor(entries.first(), "kotlin"))
        val evicted = SyntaxHighlighter.tokensFor(entries[1], "kotlin")
        assertNotSame(cached[1], evicted)
        assertSame(evicted, SyntaxHighlighter.tokensFor(entries[1], "kotlin"))
    }

    @Test
    fun tokenCacheRejectsHashCollisionsAcrossDifferentSource() {
        val cache = SyntaxTokenCache(4)
        val key = SyntaxCacheKey(
            SyntaxLanguage.Kotlin,
            "1234".hashCode(),
            4,
            false,
            nativeAlias = "kotlin",
        )
        val firstSpans = listOf(SyntaxSpan(0, 4, SyntaxTokenKind.Number))
        val secondSpans = listOf(SyntaxSpan(0, 4, SyntaxTokenKind.Keyword))
        cache.put(key, "1234", firstSpans)
        assertSame(firstSpans, cache.get(key, "1234"))
        assertNull(cache.get(key, "5678"))
        cache.put(key, "5678", secondSpans)
        assertSame(secondSpans, cache.get(key, "5678"))
    }

    @Test
    fun malformedInputNeverThrowsAndProducesBoundedSpans() {
        val snippets = listOf(
            "",
            "\n",
            "/* unclosed",
            "\"unclosed",
            "\"\"\"unclosed",
            "'''unclosed",
            "<!-- unclosed",
            "<div",
            "<?",
            "\\",
            "''",
            "\u0000\uFFFF\uD800\uDC00",
            "}}}]])))",
            "+",
            "-",
            "+++\n---\n@@ -1 +1 @@",
            "val x = 0x\n",
            "'a",
            "r#\"raw\"#",
        )
        val languages = listOf(
            "", "kotlin", "rust", "python", "js", "ts", "json", "yaml", "toml", "bash",
            "sql", "html", "xml", "css", "c", "cpp", "go", "java", "diff", "nonsense",
        )
        for (language in languages) {
            for (snippet in snippets) {
                for (diffLines in listOf(false, true)) {
                    assertMalformedCase(language, snippet, diffLines)
                }
            }
        }
    }

    @Test
    fun tokenizationIsDeterministicAndSuspendEntryMatchesSync() = runBlocking {
        val code = "fun main() { val s = \"hi\"; list.forEach { /* note */ } }"
        val first = SyntaxHighlighter.tokenize(code, "kotlin")
        val second = SyntaxHighlighter.tokenize(code, "kotlin")
        assertEquals(first, second)
        assertFalse(first.isEmpty())
        val async = SyntaxHighlighter.highlight(code, "kotlin", palette)
        val sync = SyntaxHighlighter.highlightSync(code, "kotlin", palette)
        assertEquals(code, async.text)
        assertEquals(sync.spanStyles, async.spanStyles)
    }

    @Test
    fun resolvesAliasesExtensionsAndUnknownFallsBackToPlain() {
        assertEquals(SyntaxLanguage.Kotlin, SyntaxHighlighter.resolveLanguage("kt"))
        assertEquals(SyntaxLanguage.Kotlin, SyntaxHighlighter.resolveLanguage("src/Main.kt"))
        assertEquals(SyntaxLanguage.Rust, SyntaxHighlighter.resolveLanguage("rs"))
        assertEquals(SyntaxLanguage.Python, SyntaxHighlighter.resolveLanguage("py"))
        assertEquals(SyntaxLanguage.JavaScript, SyntaxHighlighter.resolveLanguage("jsx"))
        assertEquals(SyntaxLanguage.TypeScript, SyntaxHighlighter.resolveLanguage("ts"))
        assertEquals(SyntaxLanguage.Json, SyntaxHighlighter.resolveLanguage("JSON"))
        assertEquals(SyntaxLanguage.Yaml, SyntaxHighlighter.resolveLanguage("yml"))
        assertEquals(SyntaxLanguage.Toml, SyntaxHighlighter.resolveLanguage("toml"))
        assertEquals(SyntaxLanguage.Bash, SyntaxHighlighter.resolveLanguage("sh"))
        assertEquals(SyntaxLanguage.Sql, SyntaxHighlighter.resolveLanguage("SQL"))
        assertEquals(SyntaxLanguage.Html, SyntaxHighlighter.resolveLanguage("html"))
        assertEquals(SyntaxLanguage.Xml, SyntaxHighlighter.resolveLanguage("xml"))
        assertEquals(SyntaxLanguage.Css, SyntaxHighlighter.resolveLanguage("css"))
        assertEquals(SyntaxLanguage.C, SyntaxHighlighter.resolveLanguage("c"))
        assertEquals(SyntaxLanguage.Cpp, SyntaxHighlighter.resolveLanguage("c++"))
        assertEquals(SyntaxLanguage.Go, SyntaxHighlighter.resolveLanguage("golang"))
        assertEquals(SyntaxLanguage.Java, SyntaxHighlighter.resolveLanguage("java"))
        assertEquals(SyntaxLanguage.PlainText, SyntaxHighlighter.resolveLanguage("mermaid"))
        assertEquals(SyntaxLanguage.PlainText, SyntaxHighlighter.resolveLanguage(""))
        val plain = SyntaxHighlighter.highlightSync("val x = 1 // note", "mermaid", palette)
        assertEquals("val x = 1 // note", plain.text)
        assertTrue(plain.spanStyles.isEmpty())
    }

    private fun withFakeTokenizer(
        tokenizer: SyntaxTokenizer,
        block: () -> Unit,
    ) {
        val previous = SyntaxHighlighter.syntaxTokenizer
        SyntaxHighlighter.syntaxTokenizer = tokenizer
        try {
            block()
        } finally {
            SyntaxHighlighter.syntaxTokenizer = previous
        }
    }

    private fun fakeTokenizer(result: List<SyntaxSpan>?): SyntaxTokenizer =
        object : SyntaxTokenizer {
            override fun tokenize(
                code: String,
                language: SyntaxLanguage,
                hint: String,
            ): List<SyntaxSpan>? = result
        }

    @Test
    fun fakeTokenizerSpansWinOverLegacyScanner() {
        val code = "val x = 1"
        val fake = listOf(SyntaxSpan(0, 3, SyntaxTokenKind.Comment))
        withFakeTokenizer(fakeTokenizer(fake)) {
            assertEquals(fake, SyntaxHighlighter.tokenize(code, "kotlin"))
        }
    }

    @Test
    fun nullOrEmptyTokenizerResultFallsBackToLegacyScanner() {
        val code = "val x = 1"
        val legacy = LegacySyntaxScanner.tokenize(code, SyntaxLanguage.Kotlin)
        assertTrue(legacy.any { it.kind == SyntaxTokenKind.Keyword })
        withFakeTokenizer(fakeTokenizer(null)) {
            assertEquals(legacy, SyntaxHighlighter.tokenize(code, "kotlin"))
        }
        withFakeTokenizer(fakeTokenizer(emptyList())) {
            assertEquals(legacy, SyntaxHighlighter.tokenize(code, "kotlin"))
        }
    }

    @Test
    fun invalidNativeOutputFallsBackToLegacyScanner() {
        val code = "val x = 1"
        val broken = fakeTokenizer(parseNativeSpans("[[0,9999,0]]", code))
        withFakeTokenizer(broken) {
            assertEquals(
                LegacySyntaxScanner.tokenize(code, SyntaxLanguage.Kotlin),
                SyntaxHighlighter.tokenize(code, "kotlin"),
            )
        }
    }

    @Test
    fun nativeByteOffsetsConvertToCharIndicesAcrossMultibyteAndSurrogates() {
        val code = "val s = \"café𝄞\" // x"
        val stringStart = code.indexOf('"')
        val stringEnd = stringStart + "\"café𝄞\"".length
        val commentStart = code.indexOf("//")
        fun byteOffset(charIndex: Int): Int =
            code.substring(0, charIndex).toByteArray(Charsets.UTF_8).size
        val payload = "[[${byteOffset(stringStart)},${byteOffset(stringEnd)},1]," +
            "[${byteOffset(commentStart)},${byteOffset(code.length)},2]]"
        assertEquals(
            listOf(
                SyntaxSpan(stringStart, stringEnd, SyntaxTokenKind.String),
                SyntaxSpan(commentStart, code.length, SyntaxTokenKind.Comment),
            ),
            parseNativeSpans(payload, code),
        )

        // Unpaired surrogate: one byte / one Char in the synthetic payload
        // contract validated here (real JNI payloads fail closed to legacy).
        val lone = "val \uD800 x = 1"
        val numberChar = lone.indexOf('1')
        assertEquals(
            listOf(SyntaxSpan(numberChar, numberChar + 1, SyntaxTokenKind.Number)),
            parseNativeSpans("[[$numberChar,${numberChar + 1},3]]", lone),
        )
    }

    @Test
    fun malformedNativePayloadsAreRejected() {
        val code = "café = 1"
        val rejected = listOf(
            "",
            "not json",
            "[]extra",
            "[[0,3]]",
            "[[0,3,0]",
            "[[0,3,7]]",
            "[[3,0,0]]",
            "[[0,99,0]]",
            "[[0,3,0],[2,4,1]]",
            "[[4,8,1]]",
            "[[-1,3,0]]",
        )
        for (payload in rejected) {
            assertNull(payload, parseNativeSpans(payload, code))
        }
        assertEquals(emptyList<SyntaxSpan>(), parseNativeSpans("[]", code))
        assertEquals(
            listOf(SyntaxSpan(0, 3, SyntaxTokenKind.Keyword)),
            parseNativeSpans("[[0,3,0]]", code),
        )
    }

    @Test
    fun diffOverlayDominatesSpansFromNativeTokenizer() {
        val code = "+val a = 1\n val b = 2"
        val addedEnd = code.indexOf('\n')
        val fake = listOf(
            SyntaxSpan(1, 4, SyntaxTokenKind.Keyword),
            SyntaxSpan(code.lastIndexOf('2'), code.length, SyntaxTokenKind.Number),
        )
        withFakeTokenizer(fakeTokenizer(fake)) {
            val spans = SyntaxHighlighter.tokenize(code, "kotlin", diffLines = true)
            assertEquals(
                listOf(
                    SyntaxSpan(0, addedEnd, SyntaxTokenKind.DiffAdded),
                    fake[1],
                ),
                spans,
            )
        }
    }

    private fun assertMalformedCase(language: String, snippet: String, diffLines: Boolean) {
        val spans = SyntaxHighlighter.tokenize(snippet, language, diffLines)
        for (span in spans) {
            assertTrue(span.start >= 0)
            assertTrue(span.end <= snippet.length)
            assertTrue(span.end > span.start)
        }
        val rendered = SyntaxHighlighter.highlightSync(snippet, language, palette, diffLines)
        assertEquals(snippet, rendered.text)
        assertTrue(rendered.spanStyles.all { it.item.background == Color.Unspecified })
    }

    private fun SyntaxPalette.allColors(): Set<Color> =
        setOf(keyword, string, comment, number, diffAdded, diffRemoved)
}
