package dev.aragent.core.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class UiHelpersTest {

    @Test
    fun parseMarkdownBlocksExtractsFencesHeadingsAndBullets() {
        val input = """
            # Title
            Hello **world** with `code`.
            - First item
            ```python
            def hi():
                return 1
            ```
        """.trimIndent()
        val blocks = parseMarkdownBlocks(input)
        assertEquals(4, blocks.size)
        assertEquals(MarkdownBlock.Heading(1, "Title"), blocks[0])
        assertEquals(MarkdownBlock.Paragraph("Hello **world** with `code`."), blocks[1])
        assertEquals(MarkdownBlock.Bullet("•", "First item"), blocks[2])
        assertEquals(MarkdownBlock.CodeFence("python", "def hi():\n    return 1"), blocks[3])
    }

    @Test
    fun inlineMarkdownParsesCodeInsideBold() {
        val rendered = renderInlineMarkdown(
            "Use **`bash`** and `glob` now",
            androidx.compose.ui.graphics.Color.Unspecified,
            androidx.compose.ui.graphics.Color.Unspecified,
        )
        // Pill padding spaces inside each code span double the gaps
        // around code tokens.
        assertEquals("Use  bash  and  glob  now", rendered.text)
        assertTrue(
            rendered.spanStyles.any {
                it.item.fontFamily == androidx.compose.ui.text.font.FontFamily.Monospace &&
                    it.item.fontSize == AragentMono.label.fontSize &&
                    it.item.lineHeight == AragentMono.label.lineHeight
            },
        )
    }

    @Test
    fun summarizeErrorExtractsHttp429AndModel() {
        val raw = """pi-agent run failed: Model provider error: HTTP status 429: {"error":{"code":429,"message":"You exceeded your current quota.\nMore details","model":"gemini-3.5-flash-lite"}}"""
        val parsed = summarizeError(raw)
        assertEquals("Rate limit exceeded (HTTP 429)", parsed.title)
        assertTrue(parsed.summary.contains("You exceeded your current quota."))
        assertTrue(parsed.summary.contains("gemini-3.5-flash-lite"))
        assertTrue(parsed.hasDetails)
    }

    @Test
    fun parseMarkdownBlocksParsesGfmTableWithAlignmentAndNormalisedRows() {
        val input = """
            | Name | Score | Note |
            | --- | :---: | ---: |
            | alpha | 1 |
            | beta | 2 | ok | dropped |
        """.trimIndent()
        val blocks = parseMarkdownBlocks(input)
        assertEquals(1, blocks.size)
        assertEquals(
            MarkdownBlock.Table(
                header = listOf("Name", "Score", "Note"),
                rows = listOf(
                    listOf("alpha", "1", ""),
                    listOf("beta", "2", "ok"),
                ),
            ),
            blocks[0],
        )
    }

    @Test
    fun parseMarkdownBlocksParsesTableWithoutOuterPipesAndEscapedPipes() {
        val input = """
            expr | value
            --- | ---
            a \| b | 1
        """.trimIndent()
        assertEquals(
            listOf(
                MarkdownBlock.Table(
                    header = listOf("expr", "value"),
                    rows = listOf(listOf("a | b", "1")),
                ),
            ),
            parseMarkdownBlocks(input),
        )
    }

    @Test
    fun parseMarkdownBlocksKeepsPipeLinesWithoutSeparatorAsParagraph() {
        val shortSeparator = "| a | b |\n| -- | -- |"
        assertEquals(
            listOf(MarkdownBlock.Paragraph(shortSeparator)),
            parseMarkdownBlocks(shortSeparator),
        )
        val noSeparator = "| not | a | table |\nfollowing text"
        assertEquals(
            listOf(MarkdownBlock.Paragraph(noSeparator)),
            parseMarkdownBlocks(noSeparator),
        )
    }

    @Test
    fun parseMarkdownBlocksEndsTableAtNonPipeLine() {
        val input = """
            | h | i |
            | --- | --- |
            | 1 | 2 |
            after
        """.trimIndent()
        val blocks = parseMarkdownBlocks(input)
        assertEquals(2, blocks.size)
        assertEquals(
            MarkdownBlock.Table(
                header = listOf("h", "i"),
                rows = listOf(listOf("1", "2")),
            ),
            blocks[0],
        )
        assertEquals(MarkdownBlock.Paragraph("after"), blocks[1])
    }

    @Test
    fun parseMarkdownBlocksParsesBlockquotes() {
        val input = """
            > first line
            > second **bold**
            >
            > after gap
            Following text
        """.trimIndent()
        val blocks = parseMarkdownBlocks(input)
        assertEquals(2, blocks.size)
        assertEquals(
            MarkdownBlock.Blockquote("first line\nsecond **bold**\n\nafter gap"),
            blocks[0],
        )
        assertEquals(MarkdownBlock.Paragraph("Following text"), blocks[1])
    }

    @Test
    fun parseMarkdownBlocksParsesDividerVariantsBetweenParagraphs() {
        val input = """
            before
            ---
            ***
            _ _ _
            after
        """.trimIndent()
        assertEquals(
            listOf(
                MarkdownBlock.Paragraph("before"),
                MarkdownBlock.Divider,
                MarkdownBlock.Divider,
                MarkdownBlock.Divider,
                MarkdownBlock.Paragraph("after"),
            ),
            parseMarkdownBlocks(input),
        )
    }

    @Test
    fun parseMarkdownBlocksRejectsTableWithMismatchedSeparatorColumns() {
        val input = "a | b | c\n--- | ---\n1 | 2"
        assertEquals(
            listOf(MarkdownBlock.Paragraph(input)),
            parseMarkdownBlocks(input),
        )
    }

    @Test
    fun parseMarkdownBlocksStopsTableBeforeOtherMarkdownBlocks() {
        val table = "| h |\n| --- |\n| x |"
        val expectedTable = MarkdownBlock.Table(
            header = listOf("h"),
            rows = listOf(listOf("x")),
        )
        assertEquals(
            listOf(expectedTable, MarkdownBlock.Bullet("•", "item | pipe")),
            parseMarkdownBlocks("$table\n- item | pipe"),
        )
        assertEquals(
            listOf(expectedTable, MarkdownBlock.Blockquote("quote | pipe")),
            parseMarkdownBlocks("$table\n> quote | pipe"),
        )
        assertEquals(
            listOf(expectedTable, MarkdownBlock.Heading(2, "head | pipe")),
            parseMarkdownBlocks("$table\n## head | pipe"),
        )
        assertEquals(
            listOf(expectedTable, MarkdownBlock.CodeFence("| pipe", "")),
            parseMarkdownBlocks("$table\n``` | pipe"),
        )
    }

    @Test
    fun parseMarkdownBlocksHandlesBackslashParityInTableCells() {
        val input = """
            h1 | h2
            --- | ---
            x \\| y
            x \| y | z
            x \\\| y
        """.trimIndent()
        assertEquals(
            listOf(
                MarkdownBlock.Table(
                    header = listOf("h1", "h2"),
                    rows = listOf(
                        listOf("x \\\\", "y"),
                        listOf("x | y", "z"),
                        listOf("x \\\\| y", ""),
                    ),
                ),
            ),
            parseMarkdownBlocks(input),
        )
    }

    @Test
    fun parseMarkdownBlocksPreservesBackslashesInTableCodeSpans() {
        val input = """
            | path | note |
            | --- | --- |
            | `C:\\temp` | keep |
        """.trimIndent()
        val expectedCell = """`C:\\temp`"""
        assertEquals(
            listOf(
                MarkdownBlock.Table(
                    header = listOf("path", "note"),
                    rows = listOf(listOf(expectedCell, "keep")),
                ),
            ),
            parseMarkdownBlocks(input),
        )
    }

    @Test
    fun tablePlainTextJoinsHeaderAndEveryRow() {
        val table = MarkdownBlock.Table(
            header = listOf("Name", "Score"),
            rows = listOf(listOf("alpha", "1"), listOf("", "ok")),
        )
        assertEquals("Name | Score\nalpha | 1\n  | ok", tablePlainText(table))
    }

    @Test
    fun formatCompactCountUsesTokenScale() {
        assertEquals("0", formatCompactCount(0))
        assertEquals("999", formatCompactCount(999))
        assertEquals("52.9k", formatCompactCount(52_900))
        assertEquals("1.5M", formatCompactCount(1_500_000))
        assertEquals("0", formatCompactCount(-5))
    }

    @Test
    fun formatSessionSizeUsesBinaryUnitsAndBounds() {
        assertEquals("0 B", formatSessionSize(0))
        assertEquals("1023 B", formatSessionSize(1023))
        assertEquals(
            String.format(java.util.Locale.getDefault(), "%.1f KB", 1.0),
            formatSessionSize(1024),
        )
        assertEquals(
            String.format(java.util.Locale.getDefault(), "%.1f KB", 24.0),
            formatSessionSize(24 * 1024),
        )
        assertEquals(
            String.format(java.util.Locale.getDefault(), "%.1f MB", 1.0),
            formatSessionSize(1024L * 1024),
        )
        assertEquals(
            String.format(java.util.Locale.getDefault(), "%.1f GB", 1.0),
            formatSessionSize(1024L * 1024 * 1024),
        )
        assertEquals(
            String.format(java.util.Locale.getDefault(), "%.1f GB", 1024.0),
            formatSessionSize(1024L * 1024 * 1024 * 1024),
        )
        assertEquals(null, formatSessionSize(null))
        assertEquals(null, formatSessionSize(-1))
    }
}
