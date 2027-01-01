package dev.aragent.core.chatui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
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
    fun changedLineWhitespaceVisualizesLeadingTrailingTabsAndBreaks() {
        assertEquals("····foo¶", visualizeChangedLineWhitespace("    foo"))
        assertEquals("foo···¶", visualizeChangedLineWhitespace("foo   "))
        assertEquals("→→foo¶", visualizeChangedLineWhitespace("\t\tfoo"))
        assertEquals("foo→bar¶", visualizeChangedLineWhitespace("foo\tbar"))
        // Internal spaces stay readable; only edges visualize.
        assertEquals("··foo bar··¶", visualizeChangedLineWhitespace("  foo bar  "))
        // Empty and whitespace-only changed lines stay visible.
        assertEquals("¶", visualizeChangedLineWhitespace(""))
        assertEquals("···¶", visualizeChangedLineWhitespace("   "))
        assertEquals("→¶", visualizeChangedLineWhitespace("\t"))
    }

    @Test
    fun diffWhitespaceAppliesOnlyToChangedRowsAndPreservesSpans() {
        val styled = AnnotatedString(
            "  foo  ",
            listOf(AnnotatedString.Range(SpanStyle(color = Color.Red), 2, 5)),
        )
        val context = visualizeDiffWhitespace(styled, DiffKind.Context)
        assertEquals("  foo  ", context.text)
        assertEquals(Color.Red, context.spanStyles.single().item.color)

        val added = visualizeDiffWhitespace(styled, DiffKind.Added)
        assertEquals("··foo··¶", added.text)
        val span = added.spanStyles.single()
        assertEquals(2, span.start)
        assertEquals(5, span.end)
        assertEquals(Color.Red, span.item.color)

        val removedEmpty = visualizeDiffWhitespace(AnnotatedString(""), DiffKind.Removed)
        assertEquals("¶", removedEmpty.text)
        assertTrue(removedEmpty.spanStyles.isEmpty())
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
