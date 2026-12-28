package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatStatusBarSlotTest {

    @Test
    fun indicatorOwnsFixedSlotSeparateFromModelChip() {
        assertEquals(24f, ChatStatusBarIndicatorSlotWidth.value, 0.001f)
        assertTrue(ChatStatusBarIndicatorSlotWidth < ChatStatusBarTouchMinHeight)
        // Package 7: bar minimum is the 24dp strip; tap areas expand
        // invisibly inside/above it, so touch >= minimum is expected.
        assertTrue(ChatStatusBarMinHeight <= ChatStatusBarTouchMinHeight)
        assertEquals(24f, ChatStatusBarMinHeight.value, 0.001f)
    }
}
