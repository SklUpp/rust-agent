package dev.aragent.core.chatui

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ComposerTokenLogicTest {

    @Test
    fun imeDismissEdgeFiresOnlyOnHideTransition() {
        // Wave 4: reset/clear-focus strictly on visible -> hidden.
        assertTrue(imeDismissEdge(wasVisible = true, isVisible = false))
        assertFalse(imeDismissEdge(wasVisible = false, isVisible = true))
        assertFalse(imeDismissEdge(wasVisible = true, isVisible = true))
        assertFalse(imeDismissEdge(wasVisible = false, isVisible = false))
    }

    @Test
    fun slashQueryRules() {
        assertEquals("", slashQuery("/"))
        assertEquals("mo", slashQuery("/mo"))
        assertNull(slashQuery("/new session"))
        assertNull(slashQuery("hello"))
        assertNull(slashQuery(""))
        assertNull(slashQuery("/mo\n"))
    }

    @Test
    fun atTokenRules() {
        assertEquals(0 to "", atToken("@"))
        assertEquals(6 to "src/ma", atToken("hello @src/ma"))
        assertEquals(0 to "a.kt", atToken("@a.kt"))
        // email-like: @ not at a word boundary
        assertNull(atToken("user@example.com"))
        // token already closed by whitespace
        assertNull(atToken("hi @a.kt there"))
        assertNull(atToken("no mention"))
    }

    @Test
    fun replaceAtTokenReplacesTrailingTokenOnly() {
        assertEquals("hello @src/main.kt ", replaceAtToken("hello @src/ma", 6, "src/main.kt"))
        assertEquals("@a.kt ", replaceAtToken("@a", 0, "a.kt"))
    }

    @Test
    fun replaceAtTokenKeepsTextAfterCursorInsideToken() {
        assertEquals(
            "hello @src/main.kt ma",
            replaceAtToken("hello @src/ma", 6, "src/main.kt", cursor = 11),
        )
    }

    @Test
    fun sessionStartFieldValuePutsCursorAtDraftEnd() {
        val fresh = initialComposerFieldValue("restored draft")
        assertEquals("restored draft", fresh.text)
        assertEquals(TextRange(14), fresh.selection)
        val switched = initialComposerFieldValue("another session draft")
        assertEquals(TextRange("another session draft".length), switched.selection)
    }

    @Test
    fun syncFieldValueKeepsMatchingTextAndCompositionUntouched() {
        val composing = TextFieldValue(
            text = "ni",
            selection = TextRange(2),
            composition = TextRange(0, 2),
        )
        val synced = syncComposerFieldValue(composing, "ni")
        assertTrue(composing === synced)
        assertEquals(TextRange(0, 2), synced.composition)
    }

    @Test
    fun quoteInsertPlacesCursorRightAfterInsertedFragment() {
        val old = TextFieldValue(text = "old draft", selection = TextRange(3))
        val quoted = quoteMessageInput("hi", "old draft").orEmpty()
        assertEquals("> hi\n\nold draft", quoted)
        val synced = syncComposerFieldValue(old, quoted)
        assertEquals(quoted, synced.text)
        assertEquals(TextRange("> hi\n\n".length), synced.selection)
        assertNull(synced.composition)

        val blank = TextFieldValue(text = "   ", selection = TextRange(3))
        val quotedBlank = quoteMessageInput("hi", "   ").orEmpty()
        val syncedBlank = syncComposerFieldValue(blank, quotedBlank)
        assertEquals(quotedBlank, syncedBlank.text)
        assertEquals(TextRange(quotedBlank.length), syncedBlank.selection)
    }

    @Test
    fun atInsertPlacesCursorAfterFragmentAndPreservesTail() {
        val atEnd = TextFieldValue(text = "hello @src/ma", selection = TextRange(13))
        val replaced = replaceAtTokenEdit(atEnd, 6, "src/main.kt")
        assertEquals("hello @src/main.kt ", replaced.text)
        assertEquals(TextRange("hello @src/main.kt ".length), replaced.selection)

        val midToken = TextFieldValue(text = "hello @src/ma", selection = TextRange(11))
        val midReplaced = replaceAtTokenEdit(midToken, 6, "src/main.kt")
        assertEquals("hello @src/main.kt ma", midReplaced.text)
        assertEquals(TextRange("hello @src/main.kt ".length), midReplaced.selection)

        val beforeToken = TextFieldValue(text = "hi @a", selection = TextRange(2))
        val beforeReplaced = replaceAtTokenEdit(beforeToken, 3, "a.kt")
        assertEquals("hi @a.kt @a", beforeReplaced.text)
        assertEquals(TextRange("hi @a.kt ".length), beforeReplaced.selection)
    }

    @Test
    fun composerActionStopsEmptyDraftAndSteersWithTextWhileRunning() {
        assertEquals(
            ComposerAction.Stop,
            composerAction(streaming = true, aborting = false, draft = "", hasAttachments = false),
        )
        assertEquals(
            ComposerAction.Stop,
            composerAction(streaming = true, aborting = false, draft = "  ", hasAttachments = false),
        )
        assertEquals(
            ComposerAction.Send,
            composerAction(streaming = true, aborting = false, draft = "follow up", hasAttachments = false),
        )
        assertEquals(
            ComposerAction.Send,
            composerAction(streaming = true, aborting = false, draft = "", hasAttachments = true),
        )
        assertEquals(
            ComposerAction.Cancelling,
            composerAction(streaming = true, aborting = true, draft = "", hasAttachments = false),
        )
        assertEquals(
            ComposerAction.Cancelling,
            composerAction(streaming = true, aborting = true, draft = "follow up", hasAttachments = false),
        )
        assertEquals(
            ComposerAction.Send,
            composerAction(streaming = false, aborting = true, draft = "", hasAttachments = false),
        )
    }

    @Test
    fun steerVisualModeActivatesOnlyWhileRunningWithNonEmptyDraft() {
        assertTrue(composerSteerActive(streaming = true, draft = "follow up"))
        assertFalse(composerSteerActive(streaming = true, draft = "  "))
        assertFalse(composerSteerActive(streaming = false, draft = "hi"))
    }

    @Test
    fun steerPlaceholderCarriesLeadingMarkerOnlyWhileRunning() {
        assertEquals("» Follow up", composerSteerPlaceholder("Follow up", streaming = true))
        assertEquals("Message", composerSteerPlaceholder("Message", streaming = false))
        assertEquals("", composerSteerPlaceholder("", streaming = true))
    }

    @Test
    fun steerSendUsesPrimaryContainerOnlyForRunningSend() {
        assertTrue(
            composerSendUsesPrimaryContainer(
                streaming = true,
                action = composerAction(streaming = true, aborting = false, draft = "hi", hasAttachments = false),
            ),
        )
        assertFalse(
            composerSendUsesPrimaryContainer(
                streaming = true,
                action = composerAction(streaming = true, aborting = false, draft = "", hasAttachments = false),
            ),
        )
        assertFalse(
            composerSendUsesPrimaryContainer(
                streaming = false,
                action = composerAction(streaming = false, aborting = false, draft = "hi", hasAttachments = false),
            ),
        )
    }

    @Test
    fun composerCanSendRequiresEnabledAndContent() {
        assertTrue(composerCanSend(enabled = true, sendEnabled = true, draft = "hi", hasAttachments = false))
        assertTrue(composerCanSend(enabled = true, sendEnabled = true, draft = "", hasAttachments = true))
        assertFalse(composerCanSend(enabled = true, sendEnabled = true, draft = " \n", hasAttachments = false))
        assertFalse(composerCanSend(enabled = false, sendEnabled = true, draft = "hi", hasAttachments = false))
        assertFalse(composerCanSend(enabled = true, sendEnabled = false, draft = "hi", hasAttachments = false))
    }

}
