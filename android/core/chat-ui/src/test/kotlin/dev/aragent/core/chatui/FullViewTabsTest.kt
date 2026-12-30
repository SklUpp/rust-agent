package dev.aragent.core.chatui

import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class FullViewTabsTest {

    @Test
    fun readTabsSplitMultiFileSectionsWithoutGluingOrEmptyLines() {
        val text = "Note: interpreted as 2 paths: /ws/src/A.kt:10-12, /ws/src/B.kt\n\n" +
            "── /ws/src/A.kt:10-12 ──\nline1\nline2\n\n── /ws/src/B.kt ──\nbeta\n"
        val tabs = fullViewReadTabs(text, workspaceRoot = "/ws")
        assertEquals(listOf("A.kt", "B.kt"), tabs.map { it.title })
        assertEquals(listOf("src/A.kt:10-12", "src/B.kt"), tabs.map { it.fullPath })
        assertEquals(listOf("line1\nline2", "beta"), tabs.map { it.content })
        assertEquals(listOf(10, 1), tabs.map { it.startLine })
        assertTrue(tabs.none { it.content.startsWith("\n") || it.content.endsWith("\n") || "\n\n" in it.content })
        assertTrue(fullViewReadTabs("plain\ntext\n", workspaceRoot = "/ws").isEmpty())
    }

    @Test
    fun writeTabsSplitFilesWithOwnContent() {
        val files = listOf(
            WriteFileDisplay("/ws/src/A.kt", "one\ntwo\n"),
            WriteFileDisplay("/ws/src/B.kt", "three\n"),
        )
        val tabs = fullViewWriteTabs(files, workspaceRoot = "/ws")
        assertEquals(listOf("A.kt", "B.kt"), tabs.map { it.title })
        assertEquals(listOf("src/A.kt", "src/B.kt"), tabs.map { it.fullPath })
        assertEquals(listOf("one\ntwo", "three"), tabs.map { it.content })
        assertTrue(tabs.none { it.content.startsWith("\n") || it.content.endsWith("\n") || "\n\n" in it.content })
        assertFalse(tabs[0].content.contains("three"))
    }

    @Test
    fun editTabsSplitFilesWithDiffLines() {
        val diffA = listOf(
            DiffLine("old", DiffKind.Removed, "1"),
            DiffLine("new", DiffKind.Added, "1"),
        )
        val diffB = listOf(DiffLine("ctx", DiffKind.Context, "5"))
        val files = listOf(
            EditFileDisplay("/ws/src/A.kt", diffStatsOf(diffA), diffLines = diffA),
            EditFileDisplay("/ws/src/B.kt", diffStatsOf(diffB), diffLines = diffB),
        )
        val tabs = fullViewEditTabs(files, workspaceRoot = "/ws")
        assertEquals(listOf("A.kt", "B.kt"), tabs.map { it.title })
        assertEquals(listOf("src/A.kt", "src/B.kt"), tabs.map { it.fullPath })
        assertEquals(listOf("-1|old\n+1|new", " 5|ctx"), tabs.map { it.content })
        assertTrue(tabs.all { it.isDiff && it.language == "diff" })
    }

    @Test
    fun bashPairTabsSplitCommandAndResultWithoutEmptyTabs() {
        val tabs = fullViewPairTabs(
            FullViewPairSpec(
                input = "echo hi\necho bye\n",
                output = "hi\nbye\n",
                inputLabel = "Command",
                outputLabel = "Result",
                defaultWrap = false,
            ),
        )
        assertEquals(listOf("Command", "Result"), tabs.map { it.title })
        assertEquals(listOf("echo hi\necho bye", "hi\nbye"), tabs.map { it.content })
        assertTrue(tabs.none { it.defaultWrap })
        assertTrue(tabs.none { it.content.startsWith("\n") || it.content.endsWith("\n") || "\n\n" in it.content })

        val outputOnly = fullViewPairTabs(FullViewPairSpec("", "out\n", "Command", "Result"))
        assertEquals(listOf("Result"), outputOnly.map { it.title })
        val inputOnly = fullViewPairTabs(FullViewPairSpec("echo one\n", "", "Command", "Result"))
        assertEquals(listOf("Command"), inputOnly.map { it.title })
        assertTrue(fullViewPairTabs(FullViewPairSpec("\n", "  \n", "Command", "Result")).isEmpty())
    }

    @Test
    fun gutterDigitsFollowMaxDisplayedLineNumber() {
        assertEquals(1, fullViewGutterDigits(startLine = 1, lineCount = 9))
        assertEquals(2, fullViewGutterDigits(startLine = 1, lineCount = 10))
        assertEquals(2, fullViewGutterDigits(startLine = 1, lineCount = 99))
        assertEquals(3, fullViewGutterDigits(startLine = 1, lineCount = 100))
        assertEquals(3, fullViewGutterDigits(startLine = 95, lineCount = 11))
        assertEquals(4, fullViewGutterDigits(startLine = 1000, lineCount = 1))
    }

    @Test
    fun gutterWidthUsesStrictDigitCountWithoutTwoDigitFloor() {
        assertEquals(7.dp, fullViewGutterWidthDp(7.dp, startLine = 1, lineCount = 9))
        assertEquals(14.dp, fullViewGutterWidthDp(7.dp, startLine = 1, lineCount = 10))
        assertEquals(21.dp, fullViewGutterWidthDp(7.dp, startLine = 1, lineCount = 100))
        assertEquals(28.dp, fullViewGutterWidthDp(7.dp, startLine = 990, lineCount = 11))
    }

    @Test
    fun copySelectsActiveTabOnlyAndClampsIndex() {
        val tabs = listOf(
            FullViewTab(title = "A", fullPath = "src/A.kt", content = "first"),
            FullViewTab(title = "B", fullPath = "src/B.kt", content = "second"),
        )
        assertEquals("first", fullViewActiveCopyText(tabs, 0))
        assertEquals("second", fullViewActiveCopyText(tabs, 1))
        assertEquals("second", fullViewActiveCopyText(tabs, 99))
        assertEquals("first", fullViewActiveCopyText(tabs, -1))
        assertEquals("", fullViewActiveCopyText(emptyList(), 0))
        assertEquals("B", fullViewActiveTab(tabs, 1)?.title)
        assertNull(fullViewActiveTab(emptyList(), 0))
    }

    @Test
    fun tabPositionIsOneBasedAndHiddenForSingleTab() {
        assertEquals("", fullViewTabPosition(0, 0))
        assertEquals("", fullViewTabPosition(0, 1))
        assertEquals("1/2", fullViewTabPosition(0, 2))
        assertEquals("2/3", fullViewTabPosition(1, 3))
    }

    @Test
    fun readStartLineParsesRangeSuffix() {
        assertEquals(10, fullViewStartLineOf("src/A.kt:10-55"))
        assertEquals(7, fullViewStartLineOf("src/A.kt:7"))
        assertEquals(1, fullViewStartLineOf("src/A.kt"))
        assertEquals(1, fullViewStartLineOf("src/A.kt:tag"))
    }
}
