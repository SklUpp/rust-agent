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

    private fun streamingAssistant(
        id: String,
        text: String,
        thinking: String = "",
        streaming: Boolean = true,
        cacheRead: Long? = null,
    ) = ChatTimelineItem.Message(
        ChatMessage(
            id = id,
            role = "assistant",
            text = text,
            thinking = thinking,
            streaming = streaming,
            cacheRead = cacheRead,
        ),
    )

    private fun thinkingOnly(id: String, thinking: String, streaming: Boolean = false) =
        ChatTimelineItem.Message(
            ChatMessage(id = id, role = "assistant", text = "", thinking = thinking, streaming = streaming),
        )

    private fun tool(id: String, name: String, running: Boolean = false) =
        ChatTimelineItem.Tool(ToolRun(id = id, name = name, args = "{}", running = running))

    private fun headersOf(rows: List<TimelineRow>): List<TimelineRow.TurnDigestHeader> =
        rows.filterIsInstance<TimelineRow.TurnDigestHeader>()

    private fun digestToolsOf(rows: List<TimelineRow>): List<TimelineRow.DigestTool> =
        rows.filterIsInstance<TimelineRow.DigestTool>()

    private fun toolEntriesOf(rows: List<TimelineRow>): List<TimelineRow.Entry> =
        rows.filterIsInstance<TimelineRow.Entry>().filter { it.entry is ChatTimelineItem.Tool }

    @Test
    fun consecutiveToolsFormOneDigestAtRunPosition() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read"), tool("t2", "grep"), assistant("a1")),
            running = true,
        )
        val headers = headersOf(rows)
        assertEquals(1, headers.size)
        assertEquals(listOf("t1", "t2"), headers[0].tools.map { it.id })
        assertEquals("digest-header-t1", headers[0].key)
        assertEquals(listOf("tool-t1", "tool-t2"), digestToolsOf(rows).map { it.key })
        assertTrue(toolEntriesOf(rows).isEmpty())
        val headerIndex = rows.indexOfFirst { it is TimelineRow.TurnDigestHeader }
        val toolIndex = rows.indexOfFirst { it is TimelineRow.DigestTool }
        val answerIndex = rows.indexOfFirst {
            it is TimelineRow.Entry && (it.entry as? ChatTimelineItem.Message)?.message?.role == "assistant"
        }
        assertTrue(headerIndex >= 0 && toolIndex == headerIndex + 1 && answerIndex > toolIndex)
    }

    @Test
    fun singleToolStaysStandaloneEntryWithoutDigestHeader() {
        // Prototype isList = count > 1: a lone tool is a plain
        // standalone entry (its own card), never a digest header.
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read"), assistant("a1")),
            running = true,
        )
        assertTrue(headersOf(rows).isEmpty())
        assertTrue(digestToolsOf(rows).isEmpty())
        assertEquals(listOf("tool-t1"), toolEntriesOf(rows).map { it.key })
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
        val headers = headersOf(rows)
        assertEquals(1, headers.size)
        assertEquals(listOf("t1", "t2", "t3", "t4"), headers[0].tools.map { it.id })
        assertEquals(listOf("t1", "t2", "t3", "t4"), digestToolsOf(rows).map { it.tool.id })
    }

    @Test
    fun runningToolsAppearLiveInDigest() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read", running = true), tool("t2", "bash", running = true)),
            running = true,
        )
        val headers = headersOf(rows)
        assertEquals(1, headers.size)
        assertEquals(listOf("t1", "t2"), headers[0].tools.map { it.id })
        assertTrue(headers[0].tools.all { it.running })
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
        val headers = headersOf(rows)
        assertEquals(2, headers.size)
        assertEquals(listOf("t1", "t2"), headers[0].tools.map { it.id })
        assertEquals(listOf("t3", "t4"), headers[1].tools.map { it.id })
        assertTrue(toolEntriesOf(rows).isEmpty())
    }

    @Test
    fun assistantTextSplitsSingleToolsIntoStandaloneEntries() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read"), assistant("a1"), tool("t2", "grep")),
            running = true,
        )
        assertTrue(headersOf(rows).isEmpty())
        assertEquals(listOf("tool-t1", "tool-t2"), toolEntriesOf(rows).map { it.key })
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
        val headers = headersOf(rows)
        assertEquals(1, headers.size)
        assertEquals(listOf("t1", "t2"), headers[0].tools.map { it.id })
    }

    @Test
    fun completedTurnDigestAboveAnswerHidesToolCards() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read"), tool("t2", "grep"), assistant("a1")),
            running = false,
        )
        assertTrue(toolEntriesOf(rows).isEmpty())
        val headerIndex = rows.indexOfFirst { it is TimelineRow.TurnDigestHeader }
        val answerIndex = rows.indexOfFirst {
            it is TimelineRow.Entry && (it.entry as? ChatTimelineItem.Message)?.message?.role == "assistant"
        }
        assertTrue(headerIndex >= 0 && answerIndex > headerIndex)
        val header = headersOf(rows).single()
        assertEquals(listOf("t1", "t2"), header.tools.map { it.id })
        assertEquals(listOf("t1", "t2"), digestToolsOf(rows).map { it.tool.id })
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

    @Test
    fun streamingTextRowHiddenEvenWhenItHasThinking() {
        val row = TimelineRow.Entry(
            streamingAssistant("s1", text = "hello", thinking = "why"),
            thinkingParts = listOf("why"),
        )
        assertTrue(row.isHiddenStreamingTextRow("s1"))
        val rows = buildTimelineRows(
            listOf(user("u1"), streamingAssistant("s1", text = "hello", thinking = "why")),
            running = true,
        )
        val visible = rows.withoutStreamingTextRow("s1")
        assertEquals(listOf("u1"), visible.filterIsInstance<TimelineRow.Entry>().map { it.key })
    }

    @Test
    fun thinkingOnlyStreamingRowStaysVisible() {
        val rows = buildTimelineRows(
            listOf(user("u1"), thinkingOnly("th1", "hmm", streaming = true)),
            running = true,
        )
        val visible = rows.withoutStreamingTextRow("th1")
        assertEquals(listOf("u1", "th1"), visible.filterIsInstance<TimelineRow.Entry>().map { it.key })
    }

    @Test
    fun mergedThinkingOnlyEntryStaysVisibleWhileTailStreams() {
        val rows = buildTimelineRows(
            listOf(
                user("u1"),
                thinkingOnly("th1", "first part"),
                thinkingOnly("th2", "second part", streaming = true),
            ),
            running = true,
        )
        // The merged entry is keyed by the first id and carries
        // blank text, so filtering by the streaming tail id (th2)
        // must not drop it.
        val visible = rows.withoutStreamingTextRow("th2")
        val thinkingRows = visible.filterIsInstance<TimelineRow.Entry>()
            .filter { it.thinkingParts.isNotEmpty() }
        assertEquals(1, thinkingRows.size)
        assertEquals(listOf("first part", "second part"), thinkingRows[0].thinkingParts)
    }

    @Test
    fun finalizedMessageStaysVisibleEvenWithThinking() {
        val rows = buildTimelineRows(
            listOf(user("u1"), streamingAssistant("s1", text = "done", thinking = "why", streaming = false)),
            running = false,
        )
        assertEquals(
            listOf("u1", "s1"),
            rows.withoutStreamingTextRow("s1").filterIsInstance<TimelineRow.Entry>().map { it.key },
        )
        assertEquals(rows, rows.withoutStreamingTextRow(null))
    }

    @Test
    fun streamingTextHidesActiveTurnThinkingAndDigestBlocks() {
        val rows = buildTimelineRows(
            listOf(
                user("u1"),
                thinkingOnly("th1", "hmm"),
                tool("t1", "read"),
                tool("t2", "grep"),
                streamingAssistant("s1", text = "hello"),
            ),
            running = true,
        )
        val visible = rows.withoutStreamingTextRow("s1")
        // The dock below the feed carries the text; the settled
        // thinking entry and operations digest above it hide with
        // the streaming row instead of lingering at the turn top.
        assertEquals(listOf("u1"), visible.filterIsInstance<TimelineRow.Entry>().map { it.key })
        assertTrue(headersOf(visible).isEmpty())
        assertTrue(digestToolsOf(visible).isEmpty())
    }

    @Test
    fun streamingTextKeepsPreviousTurnBlocksAndFinishedText() {
        val rows = buildTimelineRows(
            listOf(
                user("u0"),
                thinkingOnly("th0", "earlier"),
                tool("pt1", "read"),
                tool("pt2", "grep"),
                assistant("a0"),
                user("u1"),
                assistant("a1"),
                thinkingOnly("th1", "hmm"),
                streamingAssistant("s1", text = "hello"),
            ),
            running = true,
        )
        val visible = rows.withoutStreamingTextRow("s1")
        // Only the active turn's settled thinking block hides;
        // finished text segments and every previous-turn block
        // stay in their chronological positions.
        assertEquals(
            listOf("u0", "th0", "a0", "u1", "a1"),
            visible.filterIsInstance<TimelineRow.Entry>().map { it.key },
        )
        assertEquals(1, headersOf(visible).size)
        assertEquals(listOf("pt1", "pt2"), digestToolsOf(visible).map { it.tool.id })
    }

    @Test
    fun streamingTextKeepsRunningToolVisible() {
        val rows = buildTimelineRows(
            listOf(
                user("u1"),
                tool("t1", "read", running = true),
                streamingAssistant("s1", text = "hello"),
            ),
            running = true,
        )
        val visible = rows.withoutStreamingTextRow("s1")
        assertEquals(
            listOf("u1", "tool-t1"),
            visible.filterIsInstance<TimelineRow.Entry>().map { it.key },
        )
    }

    @Test
    fun streamingTextAsFirstRowHidesOnlyItself() {
        val rows = buildTimelineRows(
            listOf(streamingAssistant("s1", text = "hello")),
            running = true,
        )
        // No user entry and no preceding blocks: the scan for the
        // turn start must not run off the front of the list.
        assertTrue(rows.withoutStreamingTextRow("s1").isEmpty())
    }

    @Test
    fun turnFooterCacheReadPassesThroughZeroAndNull() {
        // Reported-zero and unreported cache reads stay distinct in
        // the summary the footer receives (hide-the-segment policy
        // is the footer's, not the projector's).
        val withZero = buildTimelineRows(
            listOf(user("u1"), streamingAssistant("s1", text = "done", streaming = false, cacheRead = 0L)),
            running = false,
        )
        assertEquals(
            0L,
            withZero.filterIsInstance<TimelineRow.TurnFooter>().single().summary.cacheRead,
        )
        val withNull = buildTimelineRows(
            listOf(user("u1"), streamingAssistant("s1", text = "done", streaming = false)),
            running = false,
        )
        assertEquals(
            null,
            withNull.filterIsInstance<TimelineRow.TurnFooter>().single().summary.cacheRead,
        )
    }

    @Test
    fun visibleDigestRowsFilterCollapsedToolsOnly() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read"), tool("t2", "grep"), assistant("a1")),
            running = true,
        )
        val collapsed = rows.visibleDigestRows(emptySet())
        assertEquals(1, headersOf(collapsed).size)
        assertTrue(digestToolsOf(collapsed).isEmpty())
        // Non-digest rows always stay (user + answer entries).
        assertEquals(
            listOf("u1", "a1"),
            collapsed.filterIsInstance<TimelineRow.Entry>().map { it.key },
        )
        val expanded = rows.visibleDigestRows(setOf("t1"))
        assertEquals(listOf("t1", "t2"), digestToolsOf(expanded).map { it.tool.id })
        // Fully expanded feeds are unchanged.
        assertEquals(rows, expanded)
    }

    @Test
    fun dataRevisionTracksDataNotRowCount() {
        val timeline = listOf(user("u1"), tool("t1", "read"))
        val revision = timelineDataRevision(timeline, running = true)
        // Same data -> same revision (expansion changes no data).
        assertEquals(revision, timelineDataRevision(timeline, running = true))
        // Append changes the revision.
        assertTrue(revision != timelineDataRevision(timeline + assistant("a1"), running = true))
        // In-place streaming growth does NOT change the revision
        // (content lengths excluded: no scroll-to-newest per token).
        val grown = timeline + streamingAssistant("s1", text = "hello world")
        val shorter = timeline + streamingAssistant("s1", text = "hi")
        assertEquals(
            timelineDataRevision(grown, running = true),
            timelineDataRevision(shorter, running = true),
        )
        // Tool finish (finishedAt appears, flags unchanged) changes it.
        val unfinished = listOf(ChatTimelineItem.Tool(ToolRun(id = "t1", name = "read", args = "{}")))
        val finished = listOf(
            ChatTimelineItem.Tool(ToolRun(id = "t1", name = "read", args = "{}", finishedAt = 123L)),
        )
        assertTrue(
            timelineDataRevision(unfinished, running = false) !=
                timelineDataRevision(finished, running = false),
        )
        // Turn-end flips (running, message streaming) and summary
        // arrival alone do NOT change the revision: counting them
        // snapped to index 0 the moment the dock handed its text
        // back to the feed card (end-of-stream jerk to the bottom).
        assertEquals(revision, timelineDataRevision(timeline, running = false))
        val streamingTail = timeline + streamingAssistant("s1", text = "done", streaming = true)
        val finalizedTail = timeline + streamingAssistant("s1", text = "done", streaming = false)
        assertEquals(
            timelineDataRevision(streamingTail, running = true),
            timelineDataRevision(finalizedTail, running = false),
        )
        assertEquals(
            revision,
            timelineDataRevision(
                timeline,
                running = false,
                summaries = listOf(UiTurnSummary(turnId = "t1", status = "completed")),
            ),
        )
    }

    @Test
    fun todoCoalescingKeepsFirstIdWithLatestContent() {
        // Standalone todo1 expanded by user (its id in expansion
        // state); todo2 lands next: the coalesced row must keep
        // todo1's id so the expansion survives, with todo2's
        // content verbatim.
        val rows = buildTimelineRows(
            listOf(
                user("u1"),
                ChatTimelineItem.Tool(ToolRun(id = "todo1", name = "todo", args = "{\"op\":\"init\"}")),
                ChatTimelineItem.Tool(ToolRun(id = "todo2", name = "todo", args = "{\"op\":\"view\"}")),
            ),
            running = true,
        )
        val kept = (toolEntriesOf(rows).single().entry as ChatTimelineItem.Tool).tool
        assertEquals("todo1", kept.id)
        assertEquals("{\"op\":\"view\"}", kept.args)
    }

    @Test
    fun todoCoalescingDoesNotChangeDigestTurnKey() {
        val before = buildTimelineRows(
            listOf(user("u1"), tool("todo1", "todo"), tool("t9", "read")),
            running = true,
        )
        val after = buildTimelineRows(
            listOf(user("u1"), tool("todo1", "todo"), tool("todo2", "todo"), tool("t9", "read")),
            running = true,
        )
        assertEquals(headersOf(before).single().key, headersOf(after).single().key)
        assertEquals("digest-header-todo1", headersOf(after).single().key)
    }

}
