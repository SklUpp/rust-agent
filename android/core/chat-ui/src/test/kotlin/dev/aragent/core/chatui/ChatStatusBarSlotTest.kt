package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatStatusBarSlotTest {

    @Test
    fun indicatorOwnsFixedSlotSeparateFromModelChip() {
        assertEquals(24f, ChatStatusBarIndicatorSlotWidth.value, 0.001f)
        assertTrue(ChatStatusBarIndicatorSlotWidth < ChatStatusBarTouchMinHeight)
        assertTrue(ChatStatusBarMinHeight <= ChatStatusBarTouchMinHeight)
        assertEquals(40f, ChatStatusBarMinHeight.value, 0.001f)
        assertEquals(48f, ChatStatusBarTouchMinHeight.value, 0.001f)
    }

    @Test
    fun fourStateIndicatorMapsEveryStatusKind() {
        assertEquals(ComposerIndicatorState.Idle, composerIndicatorState(ChatStatusKind.Ready))
        assertEquals(ComposerIndicatorState.Idle, composerIndicatorState(ChatStatusKind.Stopped))
        assertEquals(ComposerIndicatorState.Working, composerIndicatorState(ChatStatusKind.Working))
        assertEquals(ComposerIndicatorState.Waiting, composerIndicatorState(ChatStatusKind.Paused))
        assertEquals(ComposerIndicatorState.Error, composerIndicatorState(ChatStatusKind.Unreachable))
    }

    @Test
    fun thinkingMenuHiddenWhenReasoningUnsupportedEvenWithCustomLevel() {
        assertEquals(
            emptyList<String>(),
            chatThinkingMenuLevels(
                modelReasoning = false,
                declaredLevels = listOf("low", "high"),
                customThinkingLevel = "turbo",
            ),
        )
        assertEquals(
            emptyList<String>(),
            chatThinkingMenuLevels(
                modelReasoning = false,
                declaredLevels = emptyList(),
                customThinkingLevel = "turbo",
            ),
        )
        assertEquals(
            listOf("low", "high", "turbo"),
            chatThinkingMenuLevels(
                modelReasoning = true,
                declaredLevels = listOf("low", "high"),
                customThinkingLevel = " turbo ",
            ),
        )
        assertEquals(
            listOf("turbo"),
            chatThinkingMenuLevels(
                modelReasoning = null,
                declaredLevels = emptyList(),
                customThinkingLevel = "turbo",
            ),
        )
    }

    @Test
    fun menuLabelsClassifyKnownValuesAndLeaveCustomVerbatim() {
        assertEquals("none", thinkingLevelLabelKey(" None "))
        assertEquals("xhigh", thinkingLevelLabelKey("XHIGH"))
        assertNull(thinkingLevelLabelKey("turbo"))
        assertNull(thinkingLevelLabelKey(""))
        assertEquals("yolo", permissionModeLabelKey("YOLO"))
        assertEquals("readonly", permissionModeLabelKey(" readonly "))
        assertNull(permissionModeLabelKey("custom-mode"))
        CHAT_PERMISSION_MODES.forEach { mode ->
            assertEquals(mode, permissionModeLabelKey(mode))
            assertEquals(mode, permissionModeShortLabelKey(mode))
        }
        assertEquals("yolo", permissionModeShortLabelKey("YOLO"))
        assertEquals("readonly", permissionModeShortLabelKey(" readonly "))
        assertNull(permissionModeShortLabelKey("custom-mode"))
    }

    @Test
    fun dropdownActiveMarkingUsesExactThinkingAndCaseInsensitivePermission() {
        assertTrue(isDropdownOptionActive("high", "high"))
        assertFalse(isDropdownOptionActive("HIGH", "high"))
        assertFalse(isDropdownOptionActive("high", null))
        assertTrue(isDropdownOptionActive("yolo", "YOLO", ignoreCase = true))
        assertTrue(isDropdownOptionActive(" readonly ", "readonly", ignoreCase = true))
        assertFalse(isDropdownOptionActive("accept", "prompt", ignoreCase = true))
    }
}
