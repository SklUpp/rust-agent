package dev.aragent.core.chatui

import androidx.compose.ui.text.AnnotatedString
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
    fun taskApprovalPreviewNeverOpensFullView() {
        // Review fix (P1): the approval preview for `task` must not
        // open even the diff dialog; non-task tools keep opening.
        assertFalse(
            approvalPreviewCanOpenFull(canonicalToolName = "task", hasDiff = true, hasArgs = true),
        )
        assertFalse(
            approvalPreviewCanOpenFull(canonicalToolName = "task", hasDiff = false, hasArgs = true),
        )
        assertTrue(
            approvalPreviewCanOpenFull(canonicalToolName = "edit", hasDiff = true, hasArgs = false),
        )
        assertTrue(
            approvalPreviewCanOpenFull(canonicalToolName = "bash", hasDiff = false, hasArgs = true),
        )
        assertFalse(
            approvalPreviewCanOpenFull(canonicalToolName = "bash", hasDiff = false, hasArgs = false),
        )
    }

    @Test
    fun taskSurfacesNeverMapToGenericFullView() {
        // Step 2.6: `task` (running or settled) never opens the
        // generic sheet, never creates tabs, and its file count is
        // pinned to 1 regardless of family counts.
        assertTrue(isTaskTool("task"))
        assertFalse(isTaskTool("bash"))
        assertFalse(canOpenGenericFullView("task"))
        assertTrue(canOpenGenericFullView("read"))
        assertTrue(canOpenGenericFullView("bash"))
        assertEquals(
            1,
            fullViewFileCount(
                canonicalToolName = "task",
                editFileCount = 3,
                writeFileCount = 3,
                grepGroupCount = 3,
                readTargetCount = 3,
            ),
        )
        assertFalse(fullViewShowsTabs("task", fileCount = 3))
    }

    @Test
    fun tabsOnlyForMultiFileTools() {
        // Step 2.4: shells/eval and single-file families never show
        // tabs; multi-file read/write/edit/grep do.
        assertFalse(fullViewShowsTabs("bash", fileCount = 3))
        assertFalse(fullViewShowsTabs("shell", fileCount = 3))
        assertFalse(fullViewShowsTabs("eval", fileCount = 3))
        assertFalse(fullViewShowsTabs("read", fileCount = 1))
        assertFalse(fullViewShowsTabs("write", fileCount = 1))
        assertFalse(fullViewShowsTabs("edit", fileCount = 1))
        assertFalse(fullViewShowsTabs("grep", fileCount = 1))
        assertTrue(fullViewShowsTabs("read", fileCount = 2))
        assertTrue(fullViewShowsTabs("write", fileCount = 2))
        assertTrue(fullViewShowsTabs("edit", fileCount = 2))
        assertTrue(fullViewShowsTabs("apply_patch", fileCount = 2))
        assertTrue(fullViewShowsTabs("ast_edit", fileCount = 2))
        assertTrue(fullViewShowsTabs("grep", fileCount = 2))
        assertTrue(fullViewShowsTabs("ast_grep", fileCount = 2))
        assertEquals(
            3,
            fullViewFileCount("grep", editFileCount = 0, writeFileCount = 0,
                grepGroupCount = 3, readTargetCount = 0),
        )
        assertEquals(
            1,
            fullViewFileCount("bash", editFileCount = 9, writeFileCount = 9,
                grepGroupCount = 9, readTargetCount = 9),
        )
    }

    @Test
    fun headerTitleIsToolNameWithoutPathOrDotSeparator() {
        assertEquals("Read", fullViewHeaderTitle("Read", "src/A.kt"))
        assertEquals("Read", fullViewHeaderTitle("Read", ""))
        assertEquals("Bash", fullViewHeaderTitle("Bash", "  "))
        assertEquals("src/A.kt", fullViewHeaderTitle("", "src/A.kt"))
        assertFalse(fullViewHeaderTitle("Bash", "src/A.kt").contains("·"))
    }

    @Test
    fun diffRowsVisualizeWhitespaceAfterSignWhileContextAndPlainTextStayRaw() {
        assertEquals(
            "+··foo→·¶",
            fullViewDiffLineText(AnnotatedString("+  foo\t "), isDiff = true).text,
        )
        assertEquals("-¶", fullViewDiffLineText(AnnotatedString("-"), isDiff = true).text)
        assertEquals(
            " ctx ",
            fullViewDiffLineText(AnnotatedString(" ctx "), isDiff = true).text,
        )
        assertEquals(
            "+  foo\t ",
            fullViewDiffLineText(AnnotatedString("+  foo\t "), isDiff = false).text,
        )
        assertEquals(
            "+12|··foo→·¶",
            fullViewDiffLineText(AnnotatedString("+12|  foo\t "), isDiff = true).text,
        )
        assertEquals("-7|¶", fullViewDiffLineText(AnnotatedString("-7|"), isDiff = true).text)
    }

    @Test
    fun readStartLineParsesRangeSuffix() {
        assertEquals(10, fullViewStartLineOf("src/A.kt:10-55"))
        assertEquals(7, fullViewStartLineOf("src/A.kt:7"))
        assertEquals(1, fullViewStartLineOf("src/A.kt"))
        assertEquals(1, fullViewStartLineOf("src/A.kt:tag"))
    }
}
