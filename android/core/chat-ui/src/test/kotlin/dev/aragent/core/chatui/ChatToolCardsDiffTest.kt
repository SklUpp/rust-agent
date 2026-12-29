package dev.aragent.core.chatui

import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatToolCardsDiffTest {

    @Test
    fun gutterWidthIsCompactWidestNumberOnly() {
        // No separator char: digit width x the widest line number,
        // floored at two digits (the 6dp code gap is a row spacer).
        assertEquals(14.dp, diffGutterWidthDp(digitWidthDp = 7.dp, gutterDigits = 2))
        assertEquals(16.dp, diffGutterWidthDp(digitWidthDp = 8.dp, gutterDigits = 2))
        assertEquals(14.dp, diffGutterWidthDp(digitWidthDp = 7.dp, gutterDigits = 1))
    }

    @Test
    fun gutterWidthGrowsWithDigitCount() {
        assertEquals(28.dp, diffGutterWidthDp(digitWidthDp = 7.dp, gutterDigits = 4))
        assertEquals(32.dp, diffGutterWidthDp(digitWidthDp = 8.dp, gutterDigits = 4))
        assertEquals(35.dp, diffGutterWidthDp(digitWidthDp = 7.dp, gutterDigits = 5))
        assertTrue(
            diffGutterWidthDp(digitWidthDp = 7.dp, gutterDigits = 5) >
                diffGutterWidthDp(digitWidthDp = 7.dp, gutterDigits = 4),
        )
    }

    @Test
    fun grepGutterWidthUsesWidestGutterText() {
        assertEquals(14.dp, grepGutterWidthDp(digitWidthDp = 7.dp, maxGutterChars = 2))
        assertEquals(35.dp, grepGutterWidthDp(digitWidthDp = 7.dp, maxGutterChars = 5))
        assertEquals(14.dp, grepGutterWidthDp(digitWidthDp = 7.dp, maxGutterChars = 0))
    }

    @Test
    fun writeGutterWidthScalesWithLastLineDigits() {
        assertEquals(14.dp, writeGutterWidthDp(digitWidthDp = 7.dp, lineCount = 0))
        assertEquals(14.dp, writeGutterWidthDp(digitWidthDp = 7.dp, lineCount = 9))
        assertEquals(14.dp, writeGutterWidthDp(digitWidthDp = 7.dp, lineCount = 99))
        assertEquals(21.dp, writeGutterWidthDp(digitWidthDp = 7.dp, lineCount = 100))
        assertEquals(28.dp, writeGutterWidthDp(digitWidthDp = 7.dp, lineCount = 1000))
    }
}
