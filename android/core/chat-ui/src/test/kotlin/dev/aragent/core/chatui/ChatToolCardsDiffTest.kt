package dev.aragent.core.chatui

import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatToolCardsDiffTest {

    @Test
    fun gutterWidthClampsToMinimum32dp() {
        // 2 digits + pipe at a narrow digit width stays at the floor.
        assertEquals(32.dp, diffGutterWidthDp(digitWidthDp = 7.dp, gutterDigits = 2))
        assertEquals(32.dp, diffGutterWidthDp(digitWidthDp = 8.dp, gutterDigits = 2))
    }

    @Test
    fun gutterWidthGrowsWithDigitCount() {
        // digits*charWidth + pipe char + 4dp padding, past the floor.
        assertEquals(39.dp, diffGutterWidthDp(digitWidthDp = 7.dp, gutterDigits = 4))
        assertEquals(44.dp, diffGutterWidthDp(digitWidthDp = 8.dp, gutterDigits = 4))
        assertEquals(46.dp, diffGutterWidthDp(digitWidthDp = 7.dp, gutterDigits = 5))
        assertTrue(
            diffGutterWidthDp(digitWidthDp = 7.dp, gutterDigits = 5) >
                diffGutterWidthDp(digitWidthDp = 7.dp, gutterDigits = 4),
        )
    }
}
