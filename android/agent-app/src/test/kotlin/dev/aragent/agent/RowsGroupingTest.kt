package dev.aragent.agent

import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ToolRun
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class RowsGroupingTest {

    private fun user(id: String) =
        ChatTimelineItem.Message(ChatMessage(id = id, role = "user", text = "hi"))

    private fun assistant(id: String) =
        ChatTimelineItem.Message(ChatMessage(id = id, role = "assistant", text = "done"))

    private fun tool(id: String, name: String) =
        ChatTimelineItem.Tool(ToolRun(id = id, name = name, args = "{}", running = false))

    private fun groupsOf(rows: List<TimelineRow>): List<TimelineRow.ToolGroup> =
        rows.filterIsInstance<TimelineRow.ToolGroup>()

    @Test
    fun consecutiveContextToolsMergeIntoOneGroup() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read"), tool("t2", "grep"), assistant("a1")),
            running = true,
        )
        val groups = groupsOf(rows)
        assertEquals(1, groups.size)
        assertEquals(listOf("t1", "t2"), groups[0].tools.map { it.tool.id })
    }

    @Test
    fun singleContextToolStaysSingleEntry() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read"), assistant("a1")),
            running = true,
        )
        assertTrue(groupsOf(rows).isEmpty())
        assertTrue(
            rows.any { it is TimelineRow.Entry && it.entry is ChatTimelineItem.Tool },
        )
    }

    @Test
    fun contextRunBreaksAtNonContextTool() {
        val rows = buildTimelineRows(
            listOf(
                user("u1"), tool("t1", "read"), tool("t2", "grep"),
                tool("t3", "bash"), tool("t4", "read"), assistant("a1"),
            ),
            running = true,
        )
        val groups = groupsOf(rows)
        assertEquals(1, groups.size)
        assertEquals(listOf("t1", "t2"), groups[0].tools.map { it.tool.id })
    }

    @Test
    fun sameNameNonContextRunStillGroups() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "bash"), tool("t2", "bash"), assistant("a1")),
            running = true,
        )
        val groups = groupsOf(rows)
        assertEquals(1, groups.size)
        assertEquals(listOf("t1", "t2"), groups[0].tools.map { it.tool.id })
    }

    @Test
    fun runBreaksAtMessage() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read"), assistant("a1"), tool("t2", "grep")),
            running = true,
        )
        assertTrue(groupsOf(rows).isEmpty())
    }

    @Test
    fun completedTurnHidesToolCardsBehindDigestAboveAnswer() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read"), tool("t2", "grep"), assistant("a1")),
            running = false,
        )
        assertTrue(groupsOf(rows).isEmpty())
        assertTrue(rows.none { it is TimelineRow.Entry && it.entry is ChatTimelineItem.Tool })
        val digestIndex = rows.indexOfFirst { it is TimelineRow.TurnDigest }
        val answerIndex = rows.indexOfFirst {
            it is TimelineRow.Entry && (it.entry as? ChatTimelineItem.Message)?.message?.role == "assistant"
        }
        assertTrue(digestIndex >= 0 && answerIndex > digestIndex)
        val digest = rows.filterIsInstance<TimelineRow.TurnDigest>().single()
        assertEquals(listOf("t1", "t2"), digest.tools.map { it.id })
    }
}
