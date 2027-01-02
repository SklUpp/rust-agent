package dev.aragent.agent

import dev.aragent.core.chatui.ChatAttachment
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

    private fun tool(
        id: String,
        name: String,
        running: Boolean = false,
        args: String = "{}",
    ) = ChatTimelineItem.Tool(ToolRun(id = id, name = name, args = args, running = running))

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
    fun singleToolStaysStandaloneEntryWithoutDigest() {
        // A lone tool call is a normal tool card, never a one-item
        // actions digest list.
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read"), assistant("a1")),
            running = true,
        )
        assertTrue(headersOf(rows).isEmpty())
        assertTrue(digestToolsOf(rows).isEmpty())
        val entries = toolEntriesOf(rows)
        assertEquals(1, entries.size)
        assertEquals("t1", (entries.single().entry as ChatTimelineItem.Tool).tool.id)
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
    fun assistantTextSplitsToolRunsIntoChronologicalDigests() {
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
        assertEquals("digest-header-t1", headers[0].key)
        assertEquals("digest-header-t3", headers[1].key)
        assertTrue(toolEntriesOf(rows).isEmpty())
    }

    @Test
    fun assistantTextSplitsSingleToolsIntoStandaloneEntries() {
        val rows = buildTimelineRows(
            listOf(user("u1"), tool("t1", "read"), assistant("a1"), tool("t2", "grep")),
            running = true,
        )
        assertTrue(headersOf(rows).isEmpty())
        assertEquals(
            listOf("t1", "t2"),
            toolEntriesOf(rows).map { (it.entry as ChatTimelineItem.Tool).tool.id },
        )
    }

    @Test
    fun ownerSessionKeepsPerStepToolRunsAtTheirSteps() {
        // Regression (owner session): user, text1, 3 tools (step 1),
        // text2, 1 tool (step 2), text3. Step 1's 3 parallel calls
        // stay one digest after text1; step 2's lone t4 is standalone
        // after text2; text3 follows it.
        val rows = buildTimelineRows(
            listOf(
                user("u1"),
                ChatTimelineItem.Message(
                    ChatMessage(id = "a1", role = "assistant", text = "text1", stepIndex = 1),
                ),
                ChatTimelineItem.Tool(ToolRun(id = "t1", name = "read", args = "{}", stepIndex = 1)),
                ChatTimelineItem.Tool(ToolRun(id = "t2", name = "grep", args = "{}", stepIndex = 1)),
                ChatTimelineItem.Tool(ToolRun(id = "t3", name = "bash", args = "{}", stepIndex = 1)),
                ChatTimelineItem.Message(
                    ChatMessage(id = "a2", role = "assistant", text = "text2", stepIndex = 2),
                ),
                ChatTimelineItem.Tool(ToolRun(id = "t4", name = "read", args = "{}", stepIndex = 2)),
                ChatTimelineItem.Message(
                    ChatMessage(id = "a3", role = "assistant", text = "text3", stepIndex = 3),
                ),
            ),
            running = false,
        )
        val headers = headersOf(rows)
        assertEquals(1, headers.size)
        assertEquals(listOf("t1", "t2", "t3"), headers[0].tools.map { it.id })
        assertEquals("t1", headers[0].turnKey)
        assertEquals("digest-header-t1", headers[0].key)
        assertEquals(listOf("t1", "t2", "t3"), digestToolsOf(rows).map { it.tool.id })
        assertEquals(
            listOf("t4"),
            toolEntriesOf(rows).map { (it.entry as ChatTimelineItem.Tool).tool.id },
        )
        fun textIndex(id: String): Int = rows.indexOfFirst {
            it is TimelineRow.Entry &&
                (it.entry as? ChatTimelineItem.Message)?.message?.id == id
        }
        val headerIndex = rows.indexOfFirst { it is TimelineRow.TurnDigestHeader }
        val firstToolIndex = rows.indexOfFirst { it is TimelineRow.DigestTool }
        val lastDigestToolIndex = rows.indexOfLast { it is TimelineRow.DigestTool }
        assertTrue(textIndex("a1") >= 0 && headerIndex == textIndex("a1") + 1)
        assertTrue(firstToolIndex == headerIndex + 1)
        // Step 1 ends with its own footer before step 2's assistant text.
        assertTrue(textIndex("a2") == lastDigestToolIndex + 2)
        val t4Index = rows.indexOfFirst {
            it is TimelineRow.Entry && (it.entry as? ChatTimelineItem.Tool)?.tool?.id == "t4"
        }
        assertTrue(t4Index == textIndex("a2") + 1)
        // Step 2's footer separates t4 from step 3's final assistant text.
        assertTrue(textIndex("a3") == t4Index + 2)
        assertEquals(3, rows.count { it is TimelineRow.TurnFooter })
    }

    @Test
    fun thinkingBetweenToolsBreaksToolRun() {
        val rows = buildTimelineRows(
            listOf(
                user("u1"), tool("t1", "read"),
                thinkingOnly("th1", "weighing options"),
                tool("t2", "grep"), assistant("a1"),
            ),
            running = true,
        )
        assertTrue(headersOf(rows).isEmpty())
        assertEquals(
            listOf("t1", "t2"),
            toolEntriesOf(rows).map { (it.entry as ChatTimelineItem.Tool).tool.id },
        )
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
    fun streamingAssistantRowStaysInFeedWithStableKey() {
        val streamed = buildTimelineRows(
            listOf(user("u1"), streamingAssistant("s1", text = "hello", thinking = "why")),
            running = true,
        )
        val streamEntry = streamed.filterIsInstance<TimelineRow.Entry>().last()
        assertEquals("s1", streamEntry.key)
        assertEquals("hello", (streamEntry.entry as ChatTimelineItem.Message).message.text)
        val finalized = buildTimelineRows(
            listOf(user("u1"), streamingAssistant("s1", text = "hello", thinking = "why", streaming = false)),
            running = false,
        )
        assertEquals("s1", finalized.filterIsInstance<TimelineRow.Entry>().last().key)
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
    fun midTurnCompactionStaysChronologicalWhileTrailingCompactionFollowsFooter() {
        val compaction1 = ChatTimelineItem.Message(
            ChatMessage(id = "c1", role = "compaction", text = "100 → 40"),
        )
        val compaction2 = ChatTimelineItem.Message(
            ChatMessage(id = "c2", role = "compaction", text = "90 → 30"),
        )
        val rows = buildTimelineRows(
            listOf(user("u1"), compaction1, assistant("a1"), compaction2),
            running = false,
        )
        val order = rows.mapNotNull { row ->
            when (row) {
                is TimelineRow.Entry -> when (val entry = row.entry) {
                    is ChatTimelineItem.Message -> entry.message.role
                    else -> null
                }
                is TimelineRow.TurnFooter -> "footer"
                else -> null
            }
        }
        assertEquals(listOf("user", "compaction", "assistant", "footer", "compaction"), order)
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
        // todo1 expanded by user (its id in digest expansion
        // state); todo2 lands next: the coalesced digest tool must
        // keep todo1's id so the expansion survives, with todo2's
        // content verbatim. Coalescing leaves one todo, so the
        // turn digest holds exactly that one tool.
        val rows = buildTimelineRows(
            listOf(
                user("u1"),
                ChatTimelineItem.Tool(ToolRun(id = "todo1", name = "todo", args = "{\"op\":\"init\"}")),
                ChatTimelineItem.Tool(ToolRun(id = "todo2", name = "todo", args = "{\"op\":\"view\"}")),
            ),
            running = true,
        )
        assertTrue(digestToolsOf(rows).isEmpty())
        val kept = toolEntriesOf(rows).single().entry as ChatTimelineItem.Tool
        assertEquals("todo1", kept.tool.id)
        assertEquals("{\"op\":\"view\"}", kept.tool.args)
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

    @Test
    fun todoCoalescingKeepsExpansionAliveInDigestGroup() {
        // todo1 expanded by user (expansion keyed by tool id / group
        // turnKey); todo2 then grep land: the single turn digest
        // keeps turnKey = FIRST tool id (todo1), the coalesced
        // todo keeps id todo1, and visibleDigestRows with the existing
        // expandedDigestKeys={todo1} stays expanded.
        val before = buildTimelineRows(
            listOf(user("u1"), tool("todo1", "todo")),
            running = true,
        )
        assertTrue(headersOf(before).isEmpty())
        assertTrue(digestToolsOf(before).isEmpty())
        assertEquals(
            listOf("todo1"),
            toolEntriesOf(before).map { (it.entry as ChatTimelineItem.Tool).tool.id },
        )
        val after = buildTimelineRows(
            listOf(
                user("u1"),
                tool("todo1", "todo"),
                tool("todo2", "todo", args = "{\"op\":\"view\"}"),
                tool("g1", "grep"),
            ),
            running = true,
        )
        val header = headersOf(after).single()
        assertEquals("todo1", header.turnKey)
        assertEquals("digest-header-todo1", header.key)
        val expandedKeys = setOf("todo1")
        val afterExpanded = after.visibleDigestRows(expandedKeys)
        assertEquals(
            listOf("todo1", "g1"),
            digestToolsOf(afterExpanded).map { it.tool.id },
        )
        assertEquals(
            listOf("tool-todo1", "tool-g1"),
            digestToolsOf(afterExpanded).map { it.key },
        )
        // Latest todo content wins while the first id stays anchored.
        assertEquals(
            "{\"op\":\"view\"}",
            digestToolsOf(afterExpanded).single { it.tool.name == "todo" }.tool.args,
        )
    }

    @Test
    fun blankAssistantPlaceholderIsNotEmitted() {
        val blank = ChatTimelineItem.Message(
            ChatMessage(id = "blank", role = "assistant", text = ""),
        )
        val rows = buildTimelineRows(listOf(user("u1"), blank), running = true)
        assertEquals(listOf("u1"), rows.filterIsInstance<TimelineRow.Entry>().map { it.key })
        // Thinking-only assistant rows still emit (they carry signal).
        val thinkingRows = buildTimelineRows(
            listOf(user("u1"), blank, thinkingOnly("th1", "hmm")),
            running = true,
        )
        val thinkingEntry = thinkingRows.filterIsInstance<TimelineRow.Entry>()
            .single { it.key == "th1" }
        assertEquals(listOf("hmm"), thinkingEntry.thinkingParts)
        // Error-carrying and attachment-carrying blank assistants still
        // render: they carry visible signal.
        val errored = ChatTimelineItem.Message(
            ChatMessage(id = "err", role = "assistant", text = "", errorMessage = "boom"),
        )
        val attached = ChatTimelineItem.Message(
            ChatMessage(
                id = "att",
                role = "assistant",
                text = "",
                attachments = listOf(ChatAttachment(kind = "image", mime = "image/png")),
            ),
        )
        val kept = buildTimelineRows(listOf(user("u1"), errored, attached), running = false)
        assertEquals(
            listOf("u1", "err", "att"),
            kept.filterIsInstance<TimelineRow.Entry>().map { it.key },
        )
    }
}
