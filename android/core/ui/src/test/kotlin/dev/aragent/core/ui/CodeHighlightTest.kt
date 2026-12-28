package dev.aragent.core.ui

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CodeHighlightTest {

    private val palette = CodeHighlightPalette(
        keyword = Color(0xFF111111),
        string = Color(0xFF222222),
        comment = Color(0xFF333333),
        number = Color(0xFF444444),
    )

    private data class Sample(val hint: String, val code: String, val kinds: Set<CodeTokenKind>)

    @Test
    fun highlightEmitsExpectedCategoriesForEveryLanguageFamily() {
        val all = setOf(
            CodeTokenKind.Keyword,
            CodeTokenKind.String,
            CodeTokenKind.Comment,
            CodeTokenKind.Number,
        )
        val samples = listOf(
            Sample("kotlin", "fun main() { val n = 42; val s = \"hi\" // note", all),
            Sample("java", "public class A { int n = 42; String s = \"hi\"; // note", all),
            Sample("rust", "fn main() { let n = 42; let s = \"hi\"; // note", all),
            Sample("python", "def f():\n    n = 42\n    s = \"hi\" # note", all),
            Sample("typescript", "const n = 42; let s = \"hi\"; // note", all),
            Sample("javascript", "const n = 42; let s = \"hi\"; // note", all),
            Sample("go", "func main() { n := 42; s := \"hi\" } // note", all),
            Sample("json", "{\"ok\": true, \"n\": 42, \"s\": \"hi\"}", setOf(
                CodeTokenKind.Keyword, CodeTokenKind.String, CodeTokenKind.Number,
            )),
            Sample("css", "/* note */ .a { color: red; margin: 42px; content: \"hi\"; }", all),
            Sample("sh", "if true; then n=42; echo \"hi\"; fi # note", all),
            Sample("sql", "SELECT 42 FROM t WHERE s = 'hi'; -- note", all),
            Sample("c", "int main() { int n = 42; char *s = \"hi\"; // note", all),
            Sample("xml", "<!-- note --><div class=\"hi\">x</div>", setOf(
                CodeTokenKind.Keyword, CodeTokenKind.String, CodeTokenKind.Comment,
            )),
            Sample("unknown-hint", "foo = 42; bar = \"hi\" // note", setOf(
                CodeTokenKind.String, CodeTokenKind.Comment, CodeTokenKind.Number,
            )),
        )
        for (sample in samples) {
            val language = CodeHighlight.resolveLanguage(sample.hint)
            val categories = CodeHighlight.tokenize(sample.code, language).map { it.kind }.toSet()
            assertEquals("categories for ${sample.hint}", sample.kinds, categories)
            val rendered = CodeHighlight.highlight(sample.code, sample.hint, palette)
            assertEquals(sample.code, rendered.text)
            val colors = rendered.spanStyles.map { it.item.color }.toSet()
            if (CodeTokenKind.Keyword in sample.kinds) {
                assertTrue(sample.hint, palette.keyword in colors)
            }
            if (CodeTokenKind.String in sample.kinds) {
                assertTrue(sample.hint, palette.string in colors)
            }
            if (CodeTokenKind.Comment in sample.kinds) {
                assertTrue(sample.hint, palette.comment in colors)
            }
            if (CodeTokenKind.Number in sample.kinds) {
                assertTrue(sample.hint, palette.number in colors)
            }
        }
    }

    @Test
    fun highlightSpansAlignWithSourceTextAndSkipCommentsInsideStrings() {
        val code = "val url = \"https://example.com\" // tail"
        val tokens = CodeHighlight.tokenize(code, CodeLanguage.Kotlin)
        val stringToken = tokens.single { it.kind == CodeTokenKind.String }
        assertEquals("\"https://example.com\"", code.substring(stringToken.start, stringToken.end))
        val commentToken = tokens.single { it.kind == CodeTokenKind.Comment }
        assertEquals("// tail", code.substring(commentToken.start, commentToken.end))
        val rendered = CodeHighlight.highlight(code, "kotlin", palette)
        assertEquals(code, rendered.text)
        assertTrue(rendered.spanStyles.any { it.item.color == palette.keyword })
    }

    @Test
    fun highlightFallsBackToPlainTextBeyondPreviewCap() {
        val sixteenLines = (1..16).joinToString("\n") { "val n$it = $it" }
        val longLines = CodeHighlight.highlight(sixteenLines, "kotlin", palette)
        assertEquals(sixteenLines, longLines.text)
        assertTrue("16 lines must render plain", longLines.spanStyles.isEmpty())

        val fifteenLines = (1..15).joinToString("\n") { "val n$it = $it" }
        assertFalse(CodeHighlight.highlight(fifteenLines, "kotlin", palette).spanStyles.isEmpty())

        val oversized = "val x = 1 // " + "a".repeat(CodeHighlight.MAX_CODE_CHARS)
        val plain = CodeHighlight.highlight(oversized, "kotlin", palette)
        assertEquals(oversized, plain.text)
        assertTrue(plain.spanStyles.isEmpty())
        assertTrue(CodeHighlight.highlight("", "kotlin", palette).spanStyles.isEmpty())
    }

    @Test
    fun resolveLanguageAcceptsFenceAliasesExtensionsAndFilenames() {
        assertEquals(CodeLanguage.Kotlin, CodeHighlight.resolveLanguage("kt"))
        assertEquals(CodeLanguage.Kotlin, CodeHighlight.resolveLanguage("src/Main.kt"))
        assertEquals(CodeLanguage.TypeScript, CodeHighlight.resolveLanguage("ts"))
        assertEquals(CodeLanguage.JavaScript, CodeHighlight.resolveLanguage("jsx"))
        assertEquals(CodeLanguage.Python, CodeHighlight.resolveLanguage("py"))
        assertEquals(CodeLanguage.Xml, CodeHighlight.resolveLanguage("html"))
        assertEquals(CodeLanguage.Shell, CodeHighlight.resolveLanguage("bash"))
        assertEquals(CodeLanguage.Sql, CodeHighlight.resolveLanguage("SQL"))
        assertEquals(CodeLanguage.C, CodeHighlight.resolveLanguage("cpp"))
        assertEquals(CodeLanguage.Generic, CodeHighlight.resolveLanguage(""))
        assertEquals(CodeLanguage.Generic, CodeHighlight.resolveLanguage("mermaid"))
    }

    @Test
    fun rustLifetimesAreNotTreatedAsStrings() {
        val code = "fn f<'a>(x: &'a str) -> &'a str { x } // note"
        val tokens = CodeHighlight.tokenize(code, CodeLanguage.Rust)
        assertTrue(tokens.none { it.kind == CodeTokenKind.String })
        assertTrue(tokens.any { it.kind == CodeTokenKind.Comment })
    }
}
