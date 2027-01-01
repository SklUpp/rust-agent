package dev.aragent.core.chatui

import androidx.compose.ui.unit.dp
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
        }
    }

    @Test
    fun permissionToneMapsEveryKnownModeAndFallsBackNeutral() {
        assertEquals(PermissionModeTone.Danger, permissionModeTone("yolo"))
        assertEquals(PermissionModeTone.Warning, permissionModeTone("accept"))
        assertEquals(PermissionModeTone.Primary, permissionModeTone("prompt"))
        assertEquals(PermissionModeTone.Neutral, permissionModeTone("readonly"))
        assertEquals(PermissionModeTone.Neutral, permissionModeTone("custom-mode"))
        assertEquals(PermissionModeTone.Danger, permissionModeTone(" YOLO "))
    }

    @Test
    fun thinkingIndicatorShowsRawLevelNeverLocalizedLabel() {
        // The trigger text is the wire value verbatim (trimmed), so
        // a known level reads `high`, never a localized string.
        assertEquals("high", thinkingLevelDisplayText("high"))
        assertEquals("xhigh", thinkingLevelDisplayText("  xhigh  "))
        assertEquals("turbo", thinkingLevelDisplayText("turbo"))
        assertEquals("", thinkingLevelDisplayText("   "))
    }

    @Test
    fun idleHaloBreathClampsAndMonotonicBetweenBounds() {
        assertEquals(0.12f, idleHaloAlpha(0f), 0.0001f)
        assertEquals(0.28f, idleHaloAlpha(1f), 0.0001f)
        assertEquals(0.20f, idleHaloAlpha(0.5f), 0.0001f)
        assertEquals(0.12f, idleHaloAlpha(-1f), 0.0001f)
        assertEquals(0.28f, idleHaloAlpha(2f), 0.0001f)
        assertEquals(0.92f, idleHaloScale(0f), 0.0001f)
        assertEquals(1.15f, idleHaloScale(1f), 0.0001f)
        assertTrue(idleHaloScale(0.25f) < idleHaloScale(0.75f))
    }

    @Test
    fun composerControlsShareOneVisualCircleInsideTouchTarget() {
        assertEquals(40f, COMPOSER_SEND_VISUAL_SIZE.value, 0.001f)
        // 48dp touch target minus the 40dp painted circle leaves a
        // 4dp inset on every side for both `+` and send; the panel's
        // horizontal padding keeps the circle off the block edge.
        assertEquals(
            4f,
            composerControlVisualInset(48.dp, COMPOSER_SEND_VISUAL_SIZE).value,
            0.001f,
        )
        assertEquals(0f, composerControlVisualInset(40.dp, 40.dp).value, 0.001f)
    }

    @Test
    fun thinkingLabelsStayEnglishRegardlessOfLocale() {
        assertEquals("Off", thinkingLevelLabel("none"))
        assertEquals("Minimal", thinkingLevelLabel("minimal"))
        assertEquals("Low", thinkingLevelLabel("low"))
        assertEquals("Medium", thinkingLevelLabel("medium"))
        assertEquals("High", thinkingLevelLabel("high"))
        assertEquals("Extra high", thinkingLevelLabel("xhigh"))
        assertEquals("custom-level", thinkingLevelLabel("custom-level"))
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
