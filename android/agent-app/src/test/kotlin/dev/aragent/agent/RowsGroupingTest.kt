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

    private fun thinkingOnly(id: String, thinking: String, streaming: Boolean = false) =
        ChatTimelineItem.Message(
            ChatMessage(id = id, role = "assistant", text = "", thinking = thinking, streaming = streaming),
        )

    private fun tool(id: String, name: String, running: Boolean = false) =
        ChatTimelineItem.Tool(ToolRun(id = id, name = name, args = "{}", running = running))

    private fun digestsOf(rows: List<TimelineRow>): List<TimelineRow.TurnDigest> =
        rows.filterIsInstance<TimelineRow.TurnDigest>()

    private fun toolEntriesOf(rows: List<TimelineRow>): List<TimelineRow.Entry> =
        rows.filterIsInstance<TimelineRow.Entry>().filter { it.entry is ChatTimelineItem.Tool }

    @Test
    fun consecutiveToolsFormOneDigestAtRunPosition() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read"), tool("t2", "grep"), assistant("a1")),
            running = true,
        )
        val digests = digestsOf(rows)
        assertEquals(1, digests.size)
        assertEquals(listOf("t1", "t2"), digests[0].tools.map { it.id })
        assertEquals("turn-digest-t1", digests[0].key)
        assertTrue(toolEntriesOf(rows).isEmpty())
        val digestIndex = rows.indexOfFirst { it is TimelineRow.TurnDigest }
        val answerIndex = rows.indexOfFirst {
            it is TimelineRow.Entry && (it.entry as? ChatTimelineItem.Message)?.message?.role == "assistant"
        }
        assertTrue(digestIndex >= 0 && answerIndex > digestIndex)
    }

    @Test
    fun singleToolStaysSingleDigestEntry() {
        // Every non-empty tool run is a TurnDigest row (tool #1 renders
        // its plain card inside that row); no plain tool entries.
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read"), assistant("a1")),
            running = true,
        )
        val digests = digestsOf(rows)
        assertEquals(1, digests.size)
        assertEquals(listOf("t1"), digests[0].tools.map { it.id })
        assertEquals("turn-digest-t1", digests[0].key)
        assertTrue(toolEntriesOf(rows).isEmpty())
    }

    @Test
    fun mixedNameRunIsStillOneDigest() {
        val rows = buildTimelineRows(
            listOf(
                user("u1"), tool("t1", "read"), tool("t2", "grep"),
                tool("t3", "bash"), tool("t4", "read"), assistant("a1"),
            ),
            running = true,
        )
        val digests = digestsOf(rows)
        assertEquals(1, digests.size)
        assertEquals(listOf("t1", "t2", "t3", "t4"), digests[0].tools.map { it.id })
    }

    @Test
    fun runningToolsAppearLiveInDigest() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read", running = true), tool("t2", "bash", running = true)),
            running = true,
        )
        val digests = digestsOf(rows)
        assertEquals(1, digests.size)
        assertEquals(listOf("t1", "t2"), digests[0].tools.map { it.id })
        assertTrue(digests[0].tools.all { it.running })
    }

    @Test
    fun assistantTextSplitsRunsIntoSeparateDigests() {
        val rows = buildTimelineRows(
            listOf(
                user("u1"),
                tool("t1", "read"), tool("t2", "grep"),
                assistant("a1"),
                tool("t3", "bash"), tool("t4", "bash"),
                assistant("a2"),
            ),
            running = false,
        )
        val digests = digestsOf(rows)
        assertEquals(2, digests.size)
        assertEquals(listOf("t1", "t2"), digests[0].tools.map { it.id })
        assertEquals(listOf("t3", "t4"), digests[1].tools.map { it.id })
        assertTrue(toolEntriesOf(rows).isEmpty())
    }

    @Test
    fun assistantTextSplitsSingleToolsIntoSeparateDigests() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read"), assistant("a1"), tool("t2", "grep")),
            running = true,
        )
        val digests = digestsOf(rows)
        assertEquals(2, digests.size)
        assertEquals(listOf("t1"), digests[0].tools.map { it.id })
        assertEquals(listOf("t2"), digests[1].tools.map { it.id })
        assertTrue(toolEntriesOf(rows).isEmpty())
    }

    @Test
    fun thinkingBetweenToolsKeepsSameRun() {
        val rows = buildTimelineRows(
            listOf(
                user("u1"), tool("t1", "read"),
                thinkingOnly("th1", "weighing options"),
                tool("t2", "grep"), assistant("a1"),
            ),
            running = true,
        )
        val digests = digestsOf(rows)
        assertEquals(1, digests.size)
        assertEquals(listOf("t1", "t2"), digests[0].tools.map { it.id })
    }

    @Test
    fun completedTurnDigestAboveAnswerHidesToolCards() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read"), tool("t2", "grep"), assistant("a1")),
            running = false,
        )
        assertTrue(toolEntriesOf(rows).isEmpty())
        val digestIndex = rows.indexOfFirst { it is TimelineRow.TurnDigest }
        val answerIndex = rows.indexOfFirst {
            it is TimelineRow.Entry && (it.entry as? ChatTimelineItem.Message)?.message?.role == "assistant"
        }
        assertTrue(digestIndex >= 0 && answerIndex > digestIndex)
        val digest = digestsOf(rows).single()
        assertEquals(listOf("t1", "t2"), digest.tools.map { it.id })
    }

    @Test
    fun consecutiveThinkingMergesIntoOneEntryWithParts() {
        val segments = mergeConsecutiveThinking(
            listOf(
                thinkingOnly("th1", "first part"),
                thinkingOnly("th2", "second part", streaming = true),
            ),
        )
        assertEquals(1, segments.size)
        assertEquals(listOf("first part", "second part"), segments[0].thinkingParts)
        val message = (segments[0].entry as ChatTimelineItem.Message).message
        // Phase-stable identity: the merged row keeps the FIRST
        // entry's id for the whole phase (never flips to the
        // streaming id mid-phase); streaming state still follows
        // the tail entry.
        assertEquals("th1", message.id)
        assertEquals("first part\n\nsecond part", message.thinking)
        assertTrue(message.streaming)
    }

    @Test
    fun thinkingMergeBreaksAtAssistantText() {
        val segments = mergeConsecutiveThinking(
            listOf(
                thinkingOnly("th1", "first part"),
                assistant("a1"),
                thinkingOnly("th2", "second part"),
            ),
        )
        assertEquals(3, segments.size)
        assertEquals(listOf("first part"), segments[0].thinkingParts)
        assertEquals(listOf("second part"), segments[2].thinkingParts)
    }

    @Test
    fun thinkingMergesAcrossToolEntriesIntoOneBlock() {
        val segments = mergeConsecutiveThinking(
            listOf(
                thinkingOnly("th1", "first part"),
                tool("t1", "read"),
                thinkingOnly("th2", "second part", streaming = true),
                tool("t2", "grep"),
                thinkingOnly("th3", "third part"),
            ),
        )
        assertEquals(3, segments.size)
        assertEquals(listOf("first part", "second part", "third part"), segments[0].thinkingParts)
        assertTrue((segments[1].entry as ChatTimelineItem.Tool).tool.id == "t1")
        assertTrue((segments[2].entry as ChatTimelineItem.Tool).tool.id == "t2")
    }

    @Test
    fun mergedThinkingRendersAsSingleRowWithParts() {
        val rows = buildTimelineRows(
            listOf(
                user("u1"),
                thinkingOnly("th1", "first part"),
                thinkingOnly("th2", "second part"),
                assistant("a1"),
            ),
            running = false,
        )
        val thinkingRows = rows.filterIsInstance<TimelineRow.Entry>()
            .filter { it.thinkingParts.isNotEmpty() }
        assertEquals(1, thinkingRows.size)
        assertEquals(listOf("first part", "second part"), thinkingRows[0].thinkingParts)
    }

    @Test
    fun toolRunIndicesSkipsThinkingOnlyEntries() {
        val entries = listOf(
            user("u1"), tool("t1", "read"),
            thinkingOnly("th1", "hmm"),
            tool("t2", "grep"),
            assistant("a1"),
            tool("t3", "bash"),
        )
        assertEquals(listOf(listOf(1, 3), listOf(5)), toolRunIndices(entries))
    }
}
