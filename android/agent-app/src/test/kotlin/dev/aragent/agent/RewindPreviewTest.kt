package dev.aragent.agent

import dev.aragent.core.chatui.DiffKind
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RewindPreviewTest {

    private val diff = """
        diff --git a/a.kt b/a.kt
        --- a/a.kt
        +++ b/a.kt
        @@ -1,2 +1,2 @@
         context
        -old
        +new
        -gone
        +added
    """.trimIndent()

    @Test
    fun statsExcludeFileHeadersAndCountOnlyContentRows() {
        val stats = rewindDiffStats(diff)
        assertEquals(2, stats.added)
        assertEquals(2, stats.removed)
        assertEquals("+2/-2", rewindDiffStatsLabel(stats, truncated = false))
    }

    @Test
    fun truncatedStatsCarryApproxMarker() {
        assertEquals("+2/-2 ≈", rewindDiffStatsLabel(RewindDiffStats(2, 2), truncated = true))
        assertEquals("≈", rewindDiffStatsLabel(RewindDiffStats(0, 0), truncated = true))
        assertNull(rewindDiffStatsLabel(RewindDiffStats(0, 0), truncated = false))
    }

    @Test
    fun linesMapToDiffLinesAndHeadersStayContext() {
        val lines = rewindDiffLines(diff)
        assertTrue(lines.any { it.kind == DiffKind.Added && it.text == "new" })
        assertTrue(lines.any { it.kind == DiffKind.Removed && it.text == "old" })
        assertTrue(lines.any { it.kind == DiffKind.Context && it.text == "+++ b/a.kt" })
        assertTrue(lines.any { it.kind == DiffKind.Context && it.text == "--- a/a.kt" })
        assertEquals(2, lines.count { it.kind == DiffKind.Added })
        assertEquals(2, lines.count { it.kind == DiffKind.Removed })
    }

    @Test
    fun inHunkHeaderLikeContentLinesStayContent() {
        val sqlDiff = """
            diff --git a/a.sql b/a.sql
            --- a/a.sql
            +++ b/a.sql
            @@ -1,2 +1,2 @@
            --- sql comment
            +++ plus content
             context
            diff --git a/b.kt b/b.kt
            --- a/b.kt
            +++ b/b.kt
            @@ -1 +1 @@
            -old
            +new
        """.trimIndent()
        val lines = rewindDiffLines(sqlDiff)
        assertTrue(lines.any { it.kind == DiffKind.Removed && it.text == "-- sql comment" })
        assertTrue(lines.any { it.kind == DiffKind.Added && it.text == "++ plus content" })
        assertEquals(2, lines.count { it.kind == DiffKind.Context && it.text.startsWith("--- ") })
        val stats = rewindDiffStats(sqlDiff)
        assertEquals(2, stats.added)
        assertEquals(2, stats.removed)
    }

    @Test
    fun blankDiffParsesToNoLinesAndNoStats() {
        assertTrue(rewindDiffLines("   \n").isEmpty())
        val stats = rewindDiffStats("\n  \n")
        assertEquals(0, stats.added)
        assertEquals(0, stats.removed)
        assertNull(rewindDiffStatsLabel(stats, truncated = false))
    }

    @Test
    fun blankDiffDisablesFileModesButForcesChatOnlyAvailable() {
        assertTrue(rewindFilesModeEnabled(RewindMode.ChatOnly, diffBlank = true))
        assertFalse(rewindFilesModeEnabled(RewindMode.Both, diffBlank = true))
        assertFalse(rewindFilesModeEnabled(RewindMode.FilesOnly, diffBlank = true))
        assertTrue(rewindFilesModeEnabled(RewindMode.Both, diffBlank = false))
        assertTrue(rewindFilesModeEnabled(RewindMode.FilesOnly, diffBlank = false))
    }
}
