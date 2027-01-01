package dev.aragent.agent

import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ToolRun
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ApprovalScrollLinkTest {
    private fun user(id: String) =
        ChatTimelineItem.Message(ChatMessage(id = id, role = "user", text = "hi"))

    private fun assistant(id: String) =
        ChatTimelineItem.Message(ChatMessage(id = id, role = "assistant", text = "done"))

    private fun tool(id: String) =
        ChatTimelineItem.Tool(ToolRun(id = id, name = "bash", args = "{}"))

    @Test
    fun digestCallResolvesToExpandableTurnKeyAndToolRowKey() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1"), tool("t2"), assistant("a1")),
            running = false,
        )
        val target = resolveApprovalScrollTarget(rows, "t2")
        assertEquals(ApprovalScrollTarget(digestTurnKey = "t1", rowKey = "tool-t2"), target)
        // Collapsed: the tool row is hidden; expanding its digest reveals it.
        assertTrue(rows.visibleDigestRows(emptySet()).none { it.key == target!!.rowKey })
        val expanded = rows.visibleDigestRows(setOf("t1"))
        assertTrue(expanded.any { it.key == target!!.rowKey })
    }

    @Test
    fun singleToolResolvesAsStandaloneRow() {
        // A lone tool is a standalone card, not a one-item digest.
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1"), assistant("a1")),
            running = false,
        )
        val target = resolveApprovalScrollTarget(rows, "t1")
        assertEquals(ApprovalScrollTarget(digestTurnKey = null, rowKey = "tool-t1"), target)
        assertTrue(rows.visibleDigestRows(emptySet()).any { it.key == target!!.rowKey })
    }

    @Test
    fun blankOrUnknownCallIdHasNoTarget() {
        val rows = buildTimelineRows(listOf(user("u1"), tool("t1")), running = false)
        assertNull(resolveApprovalScrollTarget(rows, ""))
        assertNull(resolveApprovalScrollTarget(rows, "   "))
        assertNull(resolveApprovalScrollTarget(rows, "missing"))
        assertEquals(
            ApprovalScrollTarget(digestTurnKey = null, rowKey = "tool-t1"),
            resolveApprovalScrollTarget(rows, " t1 "),
        )
    }
}
