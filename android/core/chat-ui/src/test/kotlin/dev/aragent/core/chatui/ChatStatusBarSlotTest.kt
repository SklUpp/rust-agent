package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatStatusBarSlotTest {

    @Test
    fun indicatorOwnsFixedSlotSeparateFromModelChip() {
        assertEquals(24f, ChatStatusBarIndicatorSlotWidth.value, 0.001f)
        assertTrue(ChatStatusBarIndicatorSlotWidth < ChatStatusBarTouchMinHeight)
        assertTrue(ChatStatusBarTouchMinHeight < ChatStatusBarMinHeight)
    }
}
