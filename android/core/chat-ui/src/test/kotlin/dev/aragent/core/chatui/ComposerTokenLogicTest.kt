package dev.aragent.core.chatui

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ComposerTokenLogicTest {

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
    fun composerCanSendRequiresEnabledAndContent() {
        assertTrue(composerCanSend(enabled = true, sendEnabled = true, draft = "hi", hasAttachments = false))
        assertTrue(composerCanSend(enabled = true, sendEnabled = true, draft = "", hasAttachments = true))
        assertFalse(composerCanSend(enabled = true, sendEnabled = true, draft = " \n", hasAttachments = false))
        assertFalse(composerCanSend(enabled = false, sendEnabled = true, draft = "hi", hasAttachments = false))
        assertFalse(composerCanSend(enabled = true, sendEnabled = false, draft = "hi", hasAttachments = false))
    }

    @Test
    fun sendButtonUsesDimmedOnSurfaceFill() {
        val base = Color(0xFF112233)
        val dimmed = composerSendContainerColor(base)
        assertEquals(base.red, dimmed.red, 0.0001f)
        assertEquals(base.green, dimmed.green, 0.0001f)
        assertEquals(base.blue, dimmed.blue, 0.0001f)
        // Compose Color packs alpha into 8 bits: 0.88 lands exactly on
        // 224/255, so the pin is near-exact rather than ±1%.
        assertEquals(224f / 255f, dimmed.alpha, 0.002f)
    }
}
