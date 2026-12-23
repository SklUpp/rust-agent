package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ToolPresentationTest {

    // ---- middleTruncate ----

    @Test
    fun middleTruncateShortTextUnchanged() {
        assertEquals("short", middleTruncate("short", maxChars = 52))
        assertEquals("abcde", middleTruncate("abcde", maxChars = 5))
    }

    @Test
    fun middleTruncateBelowMinimumWidthUnchanged() {
        assertEquals("abcdef", middleTruncate("abcdef", maxChars = 3))
    }

    @Test
    fun middleTruncateMiddleTruncatesToMaxChars() {
        val text = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJ"
        val result = middleTruncate(text, maxChars = 20)
        assertEquals("abcdefghijk…CDEFGHIJ", result)
        assertEquals(20, result.length)
    }

    @Test
    fun middleTruncatePreservesLongExtensionWhole() {
        val result = middleTruncate("abcdefghijklmnopqrstuvwxyz.extensionlong", maxChars = 20)
        assertEquals("abcde….extensionlong", result)
        assertTrue(result.endsWith(".extensionlong"))
    }

    // ---- headerDeclaredArgKeys ----

    private fun strArgs(vararg pairs: Pair<String, String>): Map<String, JsonValue> =
        pairs.associate { (key, value) -> key to JsonValue.Str(value) }

    @Test
    fun headerDeclaredArgKeysBashDeclaresCommand() {
        val args = strArgs("command" to "ls -la", "cwd" to "/tmp")
        assertEquals(
            setOf("command", "cmd"),
            headerDeclaredArgKeys("bash", args, "ls -la"),
        )
    }

    @Test
    fun headerDeclaredArgKeysEmptyArgsOrBlankCollapsedDeclaresNothing() {
        assertEquals(
            emptySet<String>(),
            headerDeclaredArgKeys("bash", emptyMap(), "ls -la"),
        )
        assertEquals(
            emptySet<String>(),
            headerDeclaredArgKeys("read", strArgs("path" to "src/Foo.kt"), ""),
        )
    }

    @Test
    fun headerDeclaredArgKeysFirstKeyGuardAcceptsExactKeyValueLine() {
        val args = strArgs("path" to "src/Foo.kt")
        assertEquals(
            setOf("path"),
            headerDeclaredArgKeys("custom_tool", args, "path: src/Foo.kt"),
        )
    }

    @Test
    fun headerDeclaredArgKeysFirstKeyGuardRejectsNonExactCollapsedInput() {
        val args = strArgs("path" to "src/Foo.kt")
        assertEquals(
            emptySet<String>(),
            headerDeclaredArgKeys("custom_tool", args, "path: src/Foo.kt (modified)"),
        )
    }

    @Test
    fun headerDeclaredArgKeysFirstKeyGuardRejectsMultilineAndLongValues() {
        val multiline = strArgs("note" to "a\nb")
        assertEquals(
            emptySet<String>(),
            headerDeclaredArgKeys("custom_tool", multiline, "note: a\nb"),
        )
        val longValue = "x".repeat(61)
        val longArgs = strArgs("note" to longValue)
        assertEquals(
            emptySet<String>(),
            headerDeclaredArgKeys("custom_tool", longArgs, "note: $longValue"),
        )
    }

    @Test
    fun headerDeclaredArgKeysFirstKeyGuardRejectsUnknownKey() {
        val args = strArgs("other" to "v")
        assertEquals(
            emptySet<String>(),
            headerDeclaredArgKeys("custom_tool", args, "missing: v"),
        )
    }

    // ---- detailsDiffLines ----

    private fun detailsWithDiff(diffJsonEscaped: String): String =
        """{"diff":"$diffJsonEscaped"}"""

    @Test
    fun detailsDiffLinesStripsSingleFileHeadersBeforeHunk() {
        val json = detailsWithDiff(
            """--- a/one.txt\n+++ b/one.txt\n@@ -1,3 +1,3 @@\n-1|old\n+1|new\n 1|ctx""",
        )
        assertEquals(
            listOf(
                DiffLine(text = "@@ -1,3 +1,3 @@", kind = DiffKind.Context),
                DiffLine(text = "old", kind = DiffKind.Removed, number = "1"),
                DiffLine(text = "new", kind = DiffKind.Added, number = "1"),
                DiffLine(text = "ctx", kind = DiffKind.Context, number = "1"),
            ),
            detailsDiffLines(json),
        )
    }

    @Test
    fun detailsDiffLinesStripsMultiFileHeaderPairsBeforeEachHunk() {
        val json = detailsWithDiff(
            """--- a/one.txt\n+++ b/one.txt\n@@ -1 +1 @@\n-1|old one\n+1|new one\n--- a/two.txt\n+++ b/two.txt\n@@ -5 +5 @@\n-5|old two\n+5|new two""",
        )
        assertEquals(
            listOf(
                DiffLine(text = "@@ -1 +1 @@", kind = DiffKind.Context),
                DiffLine(text = "old one", kind = DiffKind.Removed, number = "1"),
                DiffLine(text = "new one", kind = DiffKind.Added, number = "1"),
                DiffLine(text = "@@ -5 +5 @@", kind = DiffKind.Context),
                DiffLine(text = "old two", kind = DiffKind.Removed, number = "5"),
                DiffLine(text = "new two", kind = DiffKind.Added, number = "5"),
            ),
            detailsDiffLines(json),
        )
    }

    @Test
    fun detailsDiffLinesKeepsHeaderLikeContentLineMidHunk() {
        val json = detailsWithDiff(
            """@@ -1,2 +1,2 @@\n--- removed text\n+added""",
        )
        assertEquals(
            listOf(
                DiffLine(text = "@@ -1,2 +1,2 @@", kind = DiffKind.Context),
                DiffLine(text = "-- removed text", kind = DiffKind.Removed),
                DiffLine(text = "added", kind = DiffKind.Added),
            ),
            detailsDiffLines(json),
        )
    }

    @Test
    fun detailsDiffLinesAbsentOrBlankDiffIsNull() {
        assertNull(detailsDiffLines(""))
        assertNull(detailsDiffLines("""{"path":"src/Foo.kt"}"""))
        assertNull(detailsDiffLines(detailsWithDiff("")))
    }

    // ---- stripReadSnapshotHeader ----

    @Test
    fun stripReadSnapshotHeaderMatchingPathStripsHeaderAndBlankSeparator() {
        val text = "[src/Foo.kt#abc123]\n\nline one\nline two"
        assertEquals("line one\nline two", stripReadSnapshotHeader(text, "src/Foo.kt"))
    }

    @Test
    fun stripReadSnapshotHeaderMatchingPathWithoutBlankSeparator() {
        val text = "[src/Foo.kt#abc]\nline"
        assertEquals("line", stripReadSnapshotHeader(text, "src/Foo.kt"))
    }

    @Test
    fun stripReadSnapshotHeaderMismatchedPathLeavesTextUnchanged() {
        val text = "[src/Other.kt#abc]\n\nline"
        assertEquals(text, stripReadSnapshotHeader(text, "src/Foo.kt"))
    }

    @Test
    fun stripReadSnapshotHeaderNullHintStripsHeader() {
        val text = "[src/Foo.kt#abc]\nline"
        assertEquals("line", stripReadSnapshotHeader(text, null))
    }

    @Test
    fun stripReadSnapshotHeaderNonSnapshotTextUnchanged() {
        val text = "hello\nworld"
        assertEquals(text, stripReadSnapshotHeader(text, "src/Foo.kt"))
    }

    // ---- stripWriteSuccessSentence ----

    @Test
    fun stripWriteSuccessSentenceSingleLineBecomesEmpty() {
        assertEquals(
            "",
            stripWriteSuccessSentence("Successfully wrote 42 bytes to src/Foo.kt"),
        )
    }

    @Test
    fun stripWriteSuccessSentenceKeepsFollowingLines() {
        val text = "Successfully wrote 42 bytes to src/Foo.kt\nsecond line\nthird"
        assertEquals("second line\nthird", stripWriteSuccessSentence(text))
    }

    @Test
    fun stripWriteSuccessSentenceNonMatchingTextUnchanged() {
        val text = "Wrote file\nsecond"
        assertEquals(text, stripWriteSuccessSentence(text))
        assertEquals("", stripWriteSuccessSentence(""))
    }
}
