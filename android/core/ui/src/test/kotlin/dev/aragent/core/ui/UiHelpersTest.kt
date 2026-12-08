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
    fun summarizeErrorExtractsHttp429AndModel() {
        val raw = """pi-agent run failed: Model provider error: HTTP status 429: {"error":{"code":429,"message":"You exceeded your current quota.\nMore details","model":"gemini-3.5-flash-lite"}}"""
        val parsed = summarizeError(raw)
        assertEquals("Rate limit exceeded (HTTP 429)", parsed.title)
        assertTrue(parsed.summary.contains("You exceeded your current quota."))
        assertTrue(parsed.summary.contains("gemini-3.5-flash-lite"))
        assertTrue(parsed.hasDetails)
    }
}
