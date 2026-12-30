package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class TurnDigestGroupingTest {

    private fun tool(
        id: String = "t1",
        name: String,
        args: String = "{}",
    ): ToolRun = ToolRun(id = id, name = name, args = args, running = false)

    @Test
    fun digestGroupKindMapsAllNineCategoriesAndAliases() {
        val expected = mapOf(
            "read" to DigestGroupKind.Explored,
            "read_file" to DigestGroupKind.Explored,
            "grep" to DigestGroupKind.Explored,
            "ast_grep" to DigestGroupKind.Explored,
            "glob" to DigestGroupKind.Explored,
            "find" to DigestGroupKind.Explored,
            "bash" to DigestGroupKind.Ran,
            "shell" to DigestGroupKind.Ran,
            "eval" to DigestGroupKind.Ran,
            "git" to DigestGroupKind.Ran,
            "edit" to DigestGroupKind.Edited,
            "write" to DigestGroupKind.Edited,
            "apply_patch" to DigestGroupKind.Edited,
            "patch" to DigestGroupKind.Edited,
            "ast_edit" to DigestGroupKind.Edited,
            "web_search" to DigestGroupKind.WebSearches,
            "websearch" to DigestGroupKind.WebSearches,
            "web_fetch" to DigestGroupKind.Fetched,
            "webfetch" to DigestGroupKind.Fetched,
            "task" to DigestGroupKind.Subagents,
            "subagent" to DigestGroupKind.Subagents,
            "memory" to DigestGroupKind.Memory,
            "recall" to DigestGroupKind.Memory,
            "retain" to DigestGroupKind.Memory,
            "reflect" to DigestGroupKind.Memory,
            "memory_edit" to DigestGroupKind.Memory,
            "session_search" to DigestGroupKind.Memory,
            "todo" to DigestGroupKind.Todo,
            "ask" to DigestGroupKind.Asked,
        )
        expected.forEach { (name, kind) ->
            assertEquals(name, kind, digestGroupKindOf(name))
        }
        assertEquals(DigestGroupKind.Explored, digestGroupKindOf("READ"))
        assertEquals(DigestGroupKind.Ran, digestGroupKindOf("Shell"))
        assertEquals(DigestGroupKind.Edited, digestGroupKindOf("XD://RESOLVE"))
        assertEquals(
            DigestGroupKind.Edited,
            digestGroupKindOf(
                "write",
                parseToolArgs("""{"path":"xd://resolve","content":"ok"}"""),
            ),
        )
        assertNull(digestGroupKindOf("think"))
        assertNull(digestGroupKindOf("custom_tool"))
    }

    @Test
    fun digestGroupEntriesKeepsAllNineCategoriesInPriorityOrder() {
        val runs = listOf(
            tool("1", "read", """{"path":"a.kt"}"""),
            tool("2", "grep", """{"pattern":"x"}"""),
            tool("3", "bash", """{"command":"ls"}"""),
            tool("4", "eval", """{"code":"1","language":"python"}"""),
            tool("5", "git", """{"op":"info"}"""),
            tool("6", "edit", """{"path":"a.kt","oldText":"a","newText":"b"}"""),
            tool("7", "edit", """{"path":"b.kt","oldText":"a","newText":"b"}"""),
            tool("8", "web_search", """{"query":"q"}"""),
            tool("9", "web_fetch", """{"url":"https://example.com"}"""),
            tool("10", "task", """{"agent_type":"explorer","prompt":"p"}"""),
            tool("11", "memory", """{"query":"q"}"""),
            tool("12", "session_search", """{"query":"q"}"""),
            tool("13", "todo", """{"op":"view"}"""),
            tool("14", "ask", """{"questions":[]}"""),
        )
        assertEquals(
            listOf(
                DigestGroupEntry(DigestGroupKind.Explored, 2, 2),
                DigestGroupEntry(DigestGroupKind.Ran, 3, 3),
                DigestGroupEntry(DigestGroupKind.Edited, 2, 2),
                DigestGroupEntry(DigestGroupKind.WebSearches, 1, 1),
                DigestGroupEntry(DigestGroupKind.Fetched, 1, 1),
                DigestGroupEntry(DigestGroupKind.Subagents, 1, 1),
                DigestGroupEntry(DigestGroupKind.Memory, 2, 2),
                DigestGroupEntry(DigestGroupKind.Todo, 1, 1),
                DigestGroupEntry(DigestGroupKind.Asked, 1, 1),
            ),
            digestGroupEntries(summarizeTurnDigest(runs)),
        )
    }

    @Test
    fun digestGroupEntriesUsesAliasesAndCountsDistinctEditedFilesWithCallOps() {
        fun edit(id: String, path: String) = tool(
            id,
            "edit",
            """{"path":"$path","oldText":"a","newText":"b"}""",
        )
        val entries = digestGroupEntries(
            summarizeTurnDigest(
                listOf(
                    edit("1", "a.kt"),
                    edit("2", "a.kt"),
                    edit("3", "b.kt"),
                    tool("4", "shell", """{"command":"ls"}"""),
                    tool("5", "find", """{"query":"needle"}"""),
                    tool("6", "ast_grep", """{"pat":"${'$'}A"}"""),
                ),
            ),
        )
        assertEquals(
            listOf(
                DigestGroupEntry(DigestGroupKind.Explored, 2, 2),
                DigestGroupEntry(DigestGroupKind.Ran, 1, 1),
                DigestGroupEntry(DigestGroupKind.Edited, 2, 3),
            ),
            entries,
        )
    }

    @Test
    fun digestGroupFitKeepsWholeCategoriesAndCountsHiddenOps() {
        val entries = listOf(
            DigestGroupEntry(DigestGroupKind.Explored, 3, 3),
            DigestGroupEntry(DigestGroupKind.Ran, 2, 2),
            DigestGroupEntry(DigestGroupKind.Edited, 1, 5),
            DigestGroupEntry(DigestGroupKind.Todo, 1, 1),
        )
        val widths = mapOf(
            DigestGroupKind.Explored to 100,
            DigestGroupKind.Ran to 80,
            DigestGroupKind.Edited to 90,
            DigestGroupKind.Todo to 70,
        )
        val selection = selectDigestGroups(
            entries = entries,
            availableWidthPx = 300,
            labelWidthPx = { widths.getValue(it.kind) },
            separatorWidthPx = 10,
            overflowWidthPx = { ops -> 12 + 5 * ops },
        )
        // Explored(100) + sep(10) + Ran(80) + sep(10) + +6(42) = 242;
        // adding Edited(90) would need 332 > 300, so the fold holds
        // Edited's 5 edit calls plus Todo's 1 call (not 2 categories).
        assertEquals(entries.take(2), selection.visible)
        assertEquals(6, selection.overflowOps)
    }

    @Test
    fun digestGroupFitTightensVisiblePrefixWhenWidthShrinks() {
        val entries = listOf(
            DigestGroupEntry(DigestGroupKind.Explored, 3, 3),
            DigestGroupEntry(DigestGroupKind.Ran, 2, 2),
            DigestGroupEntry(DigestGroupKind.Edited, 1, 5),
            DigestGroupEntry(DigestGroupKind.Todo, 1, 1),
        )
        val widths = mapOf(
            DigestGroupKind.Explored to 100,
            DigestGroupKind.Ran to 80,
            DigestGroupKind.Edited to 90,
            DigestGroupKind.Todo to 70,
        )
        fun fit(available: Int) = selectDigestGroups(
            entries = entries,
            availableWidthPx = available,
            labelWidthPx = { widths.getValue(it.kind) },
            separatorWidthPx = 10,
            overflowWidthPx = { ops -> 12 + 5 * ops },
        )
        // All four fit at 370 exactly (100+10+80+10+90+10+70).
        assertEquals(entries, fit(370).visible)
        assertEquals(0, fit(370).overflowOps)
        // 369 drops Todo into +1: 290 + sep(10) + +1(17) = 317 <= 369.
        assertEquals(entries.take(3), fit(369).visible)
        assertEquals(1, fit(369).overflowOps)
        // 220 fits only Explored + +8 (Ran 2 + Edited 5 + Todo 1 = 8,
        // width 52): 100 + 10 + 52 = 162.
        assertEquals(entries.take(1), fit(220).visible)
        assertEquals(8, fit(220).overflowOps)
        // 70 fits the badge alone (+11 -> 67), so zero categories remain.
        assertEquals(emptyList<DigestGroupEntry>(), fit(70).visible)
        assertEquals(11, fit(70).overflowOps)
        // 20 cannot even fit +11; the selection still folds everything
        // rather than cutting a category mid-word.
        assertEquals(emptyList<DigestGroupEntry>(), fit(20).visible)
        assertEquals(11, fit(20).overflowOps)
    }

    @Test
    fun digestGroupFitOverflowCountsEditedCallsNotHiddenFiles() {
        val selection = selectDigestGroups(
            entries = listOf(
                DigestGroupEntry(DigestGroupKind.Explored, 1, 1),
                DigestGroupEntry(DigestGroupKind.Ran, 1, 1),
                DigestGroupEntry(DigestGroupKind.Edited, 1, 5),
            ),
            availableWidthPx = 150,
            labelWidthPx = { 60 },
            separatorWidthPx = 5,
            overflowWidthPx = { ops -> 10 + ops },
        )
        // Explored(60) + sep(5) + Ran(60) + sep(5) + +5(15) = 145.
        assertEquals(
            listOf(
                DigestGroupEntry(DigestGroupKind.Explored, 1, 1),
                DigestGroupEntry(DigestGroupKind.Ran, 1, 1),
            ),
            selection.visible,
        )
        assertEquals(5, selection.overflowOps)
    }
}
