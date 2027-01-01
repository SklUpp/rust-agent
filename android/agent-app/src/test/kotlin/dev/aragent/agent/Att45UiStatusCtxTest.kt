package dev.aragent.agent

import dev.aragent.core.chatui.CHAT_PERMISSION_MODES
import dev.aragent.core.chatui.ChatStatusKind
import dev.aragent.core.chatui.chatThinkingMenuLevels
import dev.aragent.core.chatui.resolveCurrentThinkingLevel
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** ATT-45 bottom status bar context: default state plus the pure
 *  resolution plumbing behind the icon-only triggers' localized
 *  content descriptions (`thinkingLevelLabel(level)` for the
 *  Psychology icon, `permissionModeLabel(mode)` for the Security
 *  icon). JVM tests cannot load Android resources, so they guard the
 *  state and level resolution those descriptions are built from; the
 *  label keys themselves are internal to chat-ui and covered by
 *  `ChatStatusBarSlotTest` there. */
class Att45UiStatusCtxTest {

    @Test
    fun freshStateDefaultsToYoloWithoutThinkingLevel() {
        val state = AgentChatUiState()
        assertEquals("yolo", state.permissionMode)
        assertNull(state.thinkingLevel)
        assertNull(state.customThinkingLevel)
        // The default mode is one of the dropdown-offered wire names
        // whose label the Security icon announces.
        assertEquals("yolo", CHAT_PERMISSION_MODES.first())
        // Context pill starts clean: no percent/window/last-prompt
        // until a live frame lands, so nothing stale can show.
        assertNull(state.contextPercent)
        assertNull(state.contextWindowTokens)
        assertNull(state.lastAssistantPromptTokens)
    }

    @Test
    fun statusKindIsUnreachableWhileDisconnectedIdle() {
        assertEquals(
            ChatStatusKind.Unreachable,
            chatStatusKindFor(
                AgentChatUiState(connecting = false, connected = false),
            ),
        )
    }

    @Test
    fun permissionDropdownModesAreTheFourWireNames() {
        assertEquals(
            listOf("yolo", "accept", "prompt", "readonly"),
            CHAT_PERMISSION_MODES,
        )
    }

    @Test
    fun currentLevelResolvesDeclaredThenCustomThenFirstLadder() {
        assertEquals(
            "turbo",
            resolveCurrentThinkingLevel(
                thinkingLevel = null,
                customThinkingLevel = " turbo ",
                levels = emptyList(),
            ),
        )
        assertEquals(
            "low",
            resolveCurrentThinkingLevel(
                thinkingLevel = "low",
                customThinkingLevel = "turbo",
                levels = listOf("low", "high"),
            ),
        )
        assertEquals(
            listOf("low", "high", "turbo"),
            chatThinkingMenuLevels(
                modelReasoning = true,
                declaredLevels = listOf("low", "high"),
                customThinkingLevel = "turbo",
            ),
        )
    }
}
