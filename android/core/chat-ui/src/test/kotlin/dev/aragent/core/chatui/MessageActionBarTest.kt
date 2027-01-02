package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class MessageActionBarTest {

    private fun message(
        id: String = "m1",
        role: String = "user",
        text: String = "hello",
    ) = ChatMessage(id = id, role = role, text = text)

    @Test
    fun popupListsCopyAndOptionalQuoteOnly() {
        assertEquals(
            listOf(MessageContextAction.Copy, MessageContextAction.Quote),
            messageContextActions(message(role = "user"), hasQuote = true),
        )
        assertEquals(
            listOf(MessageContextAction.Copy, MessageContextAction.Quote),
            messageContextActions(message(role = "assistant"), hasQuote = true),
        )
        assertEquals(
            listOf(MessageContextAction.Copy),
            messageContextActions(message(role = "assistant"), hasQuote = false),
        )
        assertTrue(messageContextActions(message(text = "  "), hasQuote = true).isEmpty())
    }

    @Test
    fun copyPayloadIsPlainTextForAssistantAndVerbatimForUser() {
        val assistant = message(
            role = "assistant",
            text = "**bold** and `code`\n```kotlin\nval x = 1\n```",
        )
        assertEquals(
            "bold and code\nval x = 1",
            messageCopyPayload(assistant),
        )
        val user = message(role = "user", text = "*literal* user text")
        assertEquals("*literal* user text", messageCopyPayload(user))
    }

    @Test
    fun quoteFormatsEachLineAndBlankLines() {
        assertEquals("> alpha", quotedMessageText("alpha"))
        assertEquals("> a\n>\n> b", quotedMessageText("a\n\nb"))
        assertEquals("> padded", quotedMessageText("  padded  "))
        assertNull(quotedMessageText("   "))
    }

    @Test
    fun quoteCapsAtTwoThousandCharacters() {
        val exact = "x".repeat(2000)
        assertEquals("> $exact", quotedMessageText(exact))

        val long = "y".repeat(2001)
        val quoted = quotedMessageText(long).orEmpty()
        assertTrue(quoted.startsWith("> "))
        assertTrue(quoted.endsWith("…"))
        assertEquals(2000, quoted.removePrefix("> ").length)
    }

    @Test
    fun plainTextKeepsInfoStringFenceLinesInsideFence() {
        val backtick = "```\n````markdown\n**keep**\n```"
        assertEquals("````markdown\n**keep**", markdownToPlainText(backtick))
        val tilde = "~~~\n~~~kotlin\n*keep*\n~~~"
        assertEquals("~~~kotlin\n*keep*", markdownToPlainText(tilde))
    }

    @Test
    fun plainTextFencesFollowCommonMarkIndentRulesAndStripOpenerIndent() {
        // 4-space indentation is not a CommonMark fence, so the inner
        // markdown is still flattened instead of being kept as code.
        val indented = "    ```\n    **bold**\n    ```"
        assertEquals("    \n    bold", markdownToPlainText(indented))
        val fence = "  ```kotlin\n  val x = 1\n  ```"
        assertEquals("val x = 1", markdownToPlainText(fence))
        val tabbed = "  ```text\n\tx\n  ```"
        assertEquals("  x", markdownToPlainText(tabbed))
    }

    @Test
    fun plainTextStripsMarkdownButKeepsFencedCodeVerbatim() {
        val markdown = "# Title\n\n- **bold** and `code` [link](https://example.com)\n" +
            "- snake_case stays\n\n```kotlin\nval **not bold** = 1\n```\n> quoted\n1) numbered\n" +
            "* star item\n  - nested item"
        val expected = "Title\n\nbold and code link\nsnake_case stays\n\n" +
            "val **not bold** = 1\nquoted\n1. numbered\nstar item\n  nested item"
        assertEquals(expected, markdownToPlainText(markdown))
    }

    @Test
    fun quoteInputPrependsToDraft() {
        assertEquals("> hi\n\n", quoteMessageInput("hi", ""))
        assertEquals("> hi\n\n", quoteMessageInput("hi", "   "))
        assertEquals("> hi\n\n> no\n\nold draft", quoteMessageInput("hi", "> no\n\nold draft"))
        assertEquals("> hi\n\nold draft", quoteMessageInput("hi", "old draft"))
        assertNull(quoteMessageInput("   ", "old draft"))
    }
}
