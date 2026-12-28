package dev.aragent.agent

import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ChatTurnOutcome
import dev.aragent.core.chatui.ToolRun
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TimelineProjectorTest {

    private val projector = TimelineProjector(nowMs = { 999L })

    private fun message(id: String, role: String, text: String) =
        ChatTimelineItem.Message(
            ChatMessage(id = id, role = role, text = text),
        )

    @Test
    fun mapTimelineItemsProjectsRowsAndWatermark() {
        val result = projector.mapTimelineItems(
            items = listOf(
                TimelineItem.Message(seq = 1, ts = 10, turnId = "t", role = "user", text = "hi"),
                // Empty assistant bubble: skipped (seq still advances watermark).
                TimelineItem.Message(seq = 2, ts = 11, turnId = "t", role = "assistant", text = ""),
                TimelineItem.Tool(
                    seq = 3, ts = 12, turnId = "t", callId = "c1", name = "bash",
                    ok = true, finished = true, content = "done",
                ),
                // Plain completed notice: disappears via turnNotice.
                TimelineItem.Notice(seq = 4, ts = 13, turnId = "t", status = "completed"),
                TimelineItem.Notice(seq = 5, ts = 14, turnId = "t", status = "failed", reason = "boom"),
                TimelineItem.Compaction(seq = 6, ts = 15, tokensBefore = 100, tokensAfter = 40),
            ),
            interruptedTurns = listOf("t9", " "),
        )

        val texts = result.timeline.filterIsInstance<ChatTimelineItem.Message>()
            .map { it.message }
        assertEquals(listOf("user", "status", "compaction", "cancel"), texts.map { it.role })
        assertEquals("boom", texts[1].text)
        assertEquals("Context compacted | 100 → 40 tokens", texts[2].text)
        assertEquals("interrupted turn t9 (no turn.finished)", texts[3].text)
        // No snapshot scalar: falls back to the last timeline row's ts (15),
        // not the injected wall clock.
        assertEquals(15L, texts[3].createdAt)
        assertTrue(result.timeline.any { it is ChatTimelineItem.Tool && it.tool.id == "c1" })
        // Timeline-derived watermark fallback (no snapshot scalars).
        assertEquals(6L, result.maxSeq)
        assertEquals(1L, result.messageSeqById["event-1-0"])
        assertEquals(5L, result.messageSeqById["event-5-4"])
    }

    @Test
    fun mapTimelineItemsUsesClockWhenNoTimestampsExist() {
        val result = projector.mapTimelineItems(
            items = emptyList(),
            interruptedTurns = listOf("t9"),
        )
        val cancel = result.timeline.filterIsInstance<ChatTimelineItem.Message>()
            .single { it.message.role == "cancel" }
        assertEquals(999L, cancel.message.createdAt)
    }

    @Test
    fun mapTimelineItemsPrefersSnapshotScalarsForWatermark() {
        val result = projector.mapTimelineItems(
            items = listOf(
                TimelineItem.Message(seq = 3, ts = 10, turnId = "t", role = "user", text = "hi"),
            ),
            interruptedTurns = emptyList(),
            snapshotLastSeq = 42L,
        )
        assertEquals(42L, result.maxSeq)
    }

    @Test
    fun turnNoticeStatusOutranksErrorObject() {
        val cancelled = projector.turnNotice(
            status = "cancelled", errorCode = "E", errorMessage = "bad",
            reason = null, id = "n1", createdAt = 5L,
        )
        assertEquals("cancel", cancelled?.role)
        assertEquals("E: bad", cancelled?.text)

        val interrupted = projector.turnNotice(
            status = "interrupted", errorCode = null, errorMessage = null,
            reason = "agent died", id = "n2", createdAt = 6L,
        )
        assertEquals("cancel", interrupted?.role)
        assertEquals("interrupted: agent died", interrupted?.text)

        val failedWithError = projector.turnNotice(
            status = "failed", errorCode = "E", errorMessage = "bad",
            reason = "ignored", id = "n3", createdAt = 7L,
        )
        assertEquals("status", failedWithError?.role)
        assertEquals("E: bad", failedWithError?.text)

        assertNull(
            projector.turnNotice(
                status = "completed", errorCode = null, errorMessage = null,
                reason = null, id = "n4", createdAt = 8L,
            ),
        )
    }

    @Test
    fun compactionNoteCountsOnlyWhenBothPresent() {
        assertEquals(
            "Context compacted | 100 → 40 tokens",
            projector.compactionNote(100, 40, id = "c", createdAt = 1L).text,
        )
        assertEquals(
            "Context compacted",
            projector.compactionNote(null, 40, id = "c", createdAt = 1L).text,
        )
        assertEquals(
            "Context compacted",
            projector.compactionNote(0, 0, id = "c", createdAt = 1L).text,
        )
    }

    @Test
    fun latestTodoItemsParsesDetailsJsonPhases() {
        val timeline = listOf(
            ChatTimelineItem.Tool(
                ToolRun(
                    id = "todo1",
                    name = "todo",
                    args = "",
                    running = false,
                    detailsJson = """{"phases":[{"name":"Build","tasks":[{"content":"ship it","status":"in_progress","blocker":""},{"content":"test it"}]}]}""",
                ),
            ),
        )
        val items = latestTodoItems(timeline)
        assertEquals(2, items.size)
        assertEquals("ship it", items[0].content)
        assertEquals("in_progress", items[0].status)
        assertEquals("Build", items[0].phase)
        assertEquals(0, items[0].phaseIndex)
        assertEquals("pending", items[1].status)
    }

    @Test
    fun latestTodoItemsIgnoresStateLessRunningToolAndFallsBack() {
        val finished = ChatTimelineItem.Tool(
            ToolRun(
                id = "todo0",
                name = "todo",
                args = "",
                running = false,
                detailsJson = """{"phases":[{"name":"Build","tasks":[{"content":"old"}]}]}""",
            ),
        )
        val runningBlank = ChatTimelineItem.Tool(
            ToolRun(id = "todo1", name = "todo", args = "", running = true),
        )
        val fallback = latestTodoItems(listOf(finished, runningBlank))
        assertEquals(listOf("old"), fallback.map { it.content })
        // A running call that already carries structured state wins.
        val runningWithState = runningBlank.copy(
            tool = runningBlank.tool.copy(
                detailsJson = """{"phases":[{"name":"Build","tasks":[{"content":"x"}]}]}""",
            ),
        )
        val withState = latestTodoItems(listOf(finished, runningWithState))
        assertEquals(listOf("x"), withState.map { it.content })
        assertTrue(latestTodoItems(listOf(message("u1", "user", "hi"))).isEmpty())
    }

    @Test
    fun latestTodoItemsUsesNewestFinishedTodoCall() {
        fun todoTool(id: String, tasks: String) = ChatTimelineItem.Tool(
            ToolRun(
                id = id,
                name = "todo",
                args = "",
                running = false,
                detailsJson = """{"phases":[{"name":"Build","tasks":[$tasks]}]}""",
            ),
        )
        val timeline = listOf(
            todoTool("todo1", """{"content":"a","status":"completed"},{"content":"b","status":"pending"}"""),
            todoTool(
                "todo2",
                """{"content":"a","status":"completed"},{"content":"b","status":"skipped"},{"content":"c","status":"in_progress"}""",
            ),
        )
        val items = latestTodoItems(timeline)
        assertEquals(listOf("a", "b", "c"), items.map { it.content })
        assertEquals(listOf("completed", "skipped", "in_progress"), items.map { it.status })
    }

    private fun turnWithAssistantTokens() = listOf(
        ChatTimelineItem.Message(
            ChatMessage(id = "u1", role = "user", text = "hi", turnId = "turn-1"),
        ),
        ChatTimelineItem.Message(
            ChatMessage(
                id = "a1", role = "assistant", text = "done",
                tokensIn = 100L, tokensOut = 20L,
                cacheRead = 30L, cacheWrite = 5L,
                durationMs = 40L, cost = 0.5, premiumRequests = 2L,
            ),
        ),
    )

    @Test
    fun backendZeroTokenFieldsAreUsedVerbatim() {
        val rows = buildTimelineRows(
            timeline = turnWithAssistantTokens(),
            running = false,
            summaries = listOf(
                UiTurnSummary(
                    turnId = "turn-1", status = "completed",
                    tokensIn = 0L, tokensOut = 0L,
                    cacheReadTokens = 0L, cacheWriteTokens = 0L,
                    durationMs = 0L, cost = 0.0, premiumRequests = 0L,
                ),
            ),
        )
        val summary = rows.filterIsInstance<TimelineRow.TurnFooter>().single().summary
        assertEquals(0L, summary.tokensIn)
        assertEquals(0L, summary.tokensOut)
        assertEquals(0L, summary.cacheRead)
        assertEquals(0L, summary.cacheWrite)
        assertEquals(0L, summary.requestDurationMs)
        assertEquals(0.0, summary.cost!!, 0.001)
        assertEquals(0L, summary.premiumRequests)
    }

    @Test
    fun backendPositiveTokenFieldsWinOverLocalSums() {
        val rows = buildTimelineRows(
            timeline = turnWithAssistantTokens(),
            running = false,
            summaries = listOf(
                UiTurnSummary(
                    turnId = "turn-1", status = "completed",
                    tokensIn = 999L, tokensOut = 888L,
                    cacheReadTokens = 777L, cacheWriteTokens = 666L,
                    durationMs = 555L, cost = 9.5, premiumRequests = 7L,
                ),
            ),
        )
        val summary = rows.filterIsInstance<TimelineRow.TurnFooter>().single().summary
        assertEquals(999L, summary.tokensIn)
        assertEquals(888L, summary.tokensOut)
        assertEquals(777L, summary.cacheRead)
        assertEquals(666L, summary.cacheWrite)
        assertEquals(555L, summary.requestDurationMs)
        assertEquals(9.5, summary.cost!!, 0.001)
        assertEquals(7L, summary.premiumRequests)
    }

    @Test
    fun backendAbsentAndLocalAbsentTokenFieldsStayNull() {
        val rows = buildTimelineRows(
            timeline = listOf(
                ChatTimelineItem.Message(
                    ChatMessage(id = "u1", role = "user", text = "hi", turnId = "turn-1"),
                ),
                ChatTimelineItem.Message(
                    ChatMessage(id = "a1", role = "assistant", text = "done"),
                ),
            ),
            running = false,
            summaries = emptyList(),
        )
        val summary = rows.filterIsInstance<TimelineRow.TurnFooter>().single().summary
        assertNull(summary.tokensIn)
        assertNull(summary.tokensOut)
        assertNull(summary.cacheRead)
        assertNull(summary.cacheWrite)
        assertNull(summary.cost)
    }

    @Test
    fun backendTimestampsAndOutcomeAreAuthoritativeVerbatim() {
        val rows = buildTimelineRows(
            timeline = turnWithAssistantTokens(),
            running = false,
            summaries = listOf(
                UiTurnSummary(
                    turnId = "turn-1", status = "failed",
                    startedAt = 5L, finishedAt = 9_000L,
                ),
            ),
        )
        val summary = rows.filterIsInstance<TimelineRow.TurnFooter>().single().summary
        assertEquals(5L, summary.startedAt)
        assertEquals(9_000L, summary.finishedAt)
        assertEquals(ChatTurnOutcome.Failed, summary.outcome)
        // hasAssistant remains local-only.
        assertTrue(summary.hasAssistant)
        // Settled backend with null usage stays null — no local-sum
        // fallback merges in (sharpest verbatim case).
        assertEquals(null, summary.tokensIn)
        assertEquals(null, summary.tokensOut)
    }

    @Test
    fun backendCancelledAndInterruptedStatusesMapVerbatim() {
        fun outcomeOf(status: String): ChatTurnOutcome {
            val rows = buildTimelineRows(
                timeline = turnWithAssistantTokens(),
                running = false,
                summaries = listOf(
                    UiTurnSummary(
                        turnId = "turn-1", status = status,
                        startedAt = 5L, finishedAt = 9_000L,
                    ),
                ),
            )
            return rows.filterIsInstance<TimelineRow.TurnFooter>().single().summary.outcome
        }
        assertEquals(ChatTurnOutcome.Cancelled, outcomeOf("cancelled"))
        assertEquals(ChatTurnOutcome.Interrupted, outcomeOf("interrupted"))
        assertEquals(ChatTurnOutcome.Completed, outcomeOf("completed"))
    }

    @Test
    fun backendAbsentFallsBackToLocalSums() {
        val rows = buildTimelineRows(
            timeline = turnWithAssistantTokens(),
            running = false,
            summaries = emptyList(),
        )
        val summary = rows.filterIsInstance<TimelineRow.TurnFooter>().single().summary
        assertEquals(100L, summary.tokensIn)
        assertEquals(20L, summary.tokensOut)
        assertEquals(30L, summary.cacheRead)
        assertEquals(5L, summary.cacheWrite)
        assertEquals(40L, summary.requestDurationMs)
        assertEquals(0.5, summary.cost!!, 0.001)
        assertEquals(2L, summary.premiumRequests)
        assertEquals(ChatTurnOutcome.Completed, summary.outcome)
    }

    @Test
    fun openBackendSummaryFallsBackToLocalSums() {
        val rows = buildTimelineRows(
            timeline = turnWithAssistantTokens(),
            running = false,
            summaries = listOf(
                UiTurnSummary(
                    turnId = "turn-1", status = "open",
                    tokensIn = 999L, tokensOut = 888L,
                ),
            ),
        )
        val summary = rows.filterIsInstance<TimelineRow.TurnFooter>().single().summary
        assertEquals(100L, summary.tokensIn)
        assertEquals(20L, summary.tokensOut)
        assertEquals(ChatTurnOutcome.Completed, summary.outcome)
    }
}
