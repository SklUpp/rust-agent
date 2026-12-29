package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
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
}
