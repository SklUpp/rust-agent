package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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
    fun userActionSetMatchesPlanOrder() {
        assertEquals(
            listOf(
                MessageAction.Back,
                MessageAction.Copy,
                MessageAction.Select,
                MessageAction.Fork,
                MessageAction.Rewind,
            ),
            messageActionSet("user"),
        )
    }

    @Test
    fun assistantActionSetMatchesPlanOrder() {
        assertEquals(
            listOf(
                MessageAction.Back,
                MessageAction.CopyMarkdown,
                MessageAction.Select,
                MessageAction.More,
            ),
            messageActionSet("assistant"),
        )
    }

    @Test
    fun nonUserRoleUsesAssistantActionSet() {
        assertEquals(messageActionSet("assistant"), messageActionSet("system"))
    }

    @Test
    fun openTargetsMessageWithoutSelectionSheet() {
        val target = message()
        val state = MessageActionBarState().show(target)
        assertTrue(state.barVisible)
        assertEquals(target, state.message)
        assertFalse(state.selectionOpen)
    }

    @Test
    fun openSelectionRequiresTargetAndCloseKeepsBar() {
        val empty = MessageActionBarState().openSelection()
        assertFalse(empty.barVisible)
        assertFalse(empty.selectionOpen)

        val target = message()
        val selecting = MessageActionBarState().show(target).openSelection()
        assertTrue(selecting.selectionOpen)
        assertEquals(target, selecting.message)

        val closedSheet = selecting.closeSelection()
        assertFalse(closedSheet.selectionOpen)
        assertEquals(target, closedSheet.message)
        assertTrue(closedSheet.barVisible)
    }

    @Test
    fun dismissClearsTargetAndSelection() {
        val dismissed = MessageActionBarState()
            .show(message())
            .openSelection()
            .dismiss()
        assertFalse(dismissed.barVisible)
        assertNull(dismissed.message)
        assertFalse(dismissed.selectionOpen)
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
