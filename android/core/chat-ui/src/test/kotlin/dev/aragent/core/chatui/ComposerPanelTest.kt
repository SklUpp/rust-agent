package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ComposerPanelTest {
    @Test
    fun slashCommandClearsDraftBeforeInvokingHandler() {
        val order = mutableListOf<String>()
        applySlashCommand(
            command = ChatSlashCommand("compact"),
            onDraftChange = { order += "draft:$it" },
            onSlashCommand = { order += "slash:${it.name}" },
        )
        assertEquals(listOf("draft:", "slash:compact"), order)
    }

    @Test
    fun inlineFieldCapsAt280dpAndFullscreenUsesThreeQuarterScreen() {
        assertEquals(280f, ComposerInputMaxHeight.value, 0.001f)
        assertEquals(280f, composerFieldMaxHeight(expanded = false, screenHeightDp = 800).value, 0.001f)
        assertEquals(600f, composerFieldMaxHeight(expanded = true, screenHeightDp = 800).value, 0.001f)
        assertEquals(0f, composerFieldMaxHeight(expanded = true, screenHeightDp = 0).value, 0.001f)
    }

    @Test
    fun inlineCapAppliesOnEveryScreenHeight() {
        assertEquals(280f, composerFieldMaxHeight(expanded = false, screenHeightDp = 320).value, 0.001f)
        assertEquals(280f, composerFieldMaxHeight(expanded = false, screenHeightDp = 1200).value, 0.001f)
    }

    @Test
    fun composerOverflowMovesWholeEditorToStackedLayout() {
        assertFalse(composerInputOverflows(fullscreen = false, draft = "short", narrowLineCount = 1))
        assertTrue(composerInputOverflows(fullscreen = false, draft = "short\n", narrowLineCount = 1))
        assertTrue(composerInputOverflows(fullscreen = false, draft = "long", narrowLineCount = 2))
        assertTrue(composerInputOverflows(fullscreen = true, draft = "short", narrowLineCount = 1))
    }
}
