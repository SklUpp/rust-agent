package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Test

class AskCardMarkdownTest {

    @Test
    fun stripMarkdownLiteRemovesBacktickMarkers() {
        assertEquals("run code now", stripMarkdownLite("run `code` now"))
        assertEquals("code", stripMarkdownLite("```code```"))
    }

    @Test
    fun stripMarkdownLiteRemovesEmphasisMarkers() {
        assertEquals("bold and strong", stripMarkdownLite("**bold** and __strong__"))
        assertEquals("italic and em", stripMarkdownLite("*italic* and _em_"))
    }

    @Test
    fun stripMarkdownLiteKeepsLinkTextOnly() {
        assertEquals("see docs", stripMarkdownLite("see [docs](https://example.com/a?b=1)"))
    }

    @Test
    fun stripMarkdownLiteLeavesPlainTextUntouched() {
        assertEquals("plain label", stripMarkdownLite("plain label"))
        assertEquals("snake_case_name", stripMarkdownLite("snake_case_name"))
        assertEquals("2 * 3 = 6", stripMarkdownLite("2 * 3 = 6"))
    }
}
