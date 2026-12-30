package dev.aragent.agent

import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ChatTurnOutcome
import dev.aragent.core.chatui.ToolRun
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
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
                cacheRead = 30L,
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
                    cacheReadTokens = 0L,
                    durationMs = 0L, cost = 0.0, premiumRequests = 0L,
                ),
            ),
        )
        val summary = rows.filterIsInstance<TimelineRow.TurnFooter>().single().summary
        assertEquals(0L, summary.tokensIn)
        assertEquals(0L, summary.tokensOut)
        assertEquals(0L, summary.cacheRead)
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
                    cacheReadTokens = 777L,
                    durationMs = 555L, cost = 9.5, premiumRequests = 7L,
                ),
            ),
        )
        val summary = rows.filterIsInstance<TimelineRow.TurnFooter>().single().summary
        assertEquals(999L, summary.tokensIn)
        assertEquals(888L, summary.tokensOut)
        assertEquals(777L, summary.cacheRead)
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

    private fun stepUser(id: String = "u1", turnId: String = "turn-1") =
        ChatTimelineItem.Message(
            ChatMessage(id = id, role = "user", text = "hi", turnId = turnId),
        )

    private fun stepAssistant(id: String, text: String, stepIndex: Int, turnId: String = "turn-1") =
        ChatTimelineItem.Message(
            ChatMessage(
                id = id, role = "assistant", text = text,
                turnId = turnId, stepIndex = stepIndex,
            ),
        )

    private fun stepTool(id: String, stepIndex: Int, name: String = "read", turnId: String = "turn-1") =
        ChatTimelineItem.Tool(
            ToolRun(
                id = id, name = name, args = "{}", running = false,
                turnId = turnId, stepIndex = stepIndex,
            ),
        )

    private fun stepThinking(id: String, thinking: String, stepIndex: Int = 0) =
        ChatTimelineItem.Message(
            ChatMessage(
                id = id, role = "assistant", text = "", thinking = thinking,
                turnId = "turn-1", stepIndex = stepIndex,
            ),
        )

    @Test
    fun adjacentStepsWithSingleToolsStaySeparate() {
        val timeline = listOf(
            stepUser(),
            stepAssistant("a1", "first step", stepIndex = 1),
            stepTool("t1", stepIndex = 1),
            stepAssistant("a2", "second step", stepIndex = 2),
            stepTool("t2", stepIndex = 2),
        )
        val rows = buildTimelineRows(timeline, running = false)
        assertTrue(rows.filterIsInstance<TimelineRow.TurnDigestHeader>().isEmpty())
        assertTrue(rows.filterIsInstance<TimelineRow.DigestTool>().isEmpty())
        assertEquals(
            listOf("tool-t1", "tool-t2"),
            rows.filterIsInstance<TimelineRow.Entry>()
                .filter { it.entry is ChatTimelineItem.Tool }
                .map { it.key },
        )
        val turn = buildTurns(timeline, running = false).single()
        assertEquals("u1", turn.userMessage?.id)
        assertEquals(listOf(1, 2), turn.steps.map { it.index })
        assertEquals(listOf("turn-1#1", "turn-1#2"), turn.steps.map { it.key })
    }

    @Test
    fun sameStepToolsDigestTogetherWithoutMergingAdjacentStep() {
        val timeline = listOf(
            stepUser(),
            stepAssistant("a1", "step one", stepIndex = 1),
            stepTool("t1", stepIndex = 1),
            stepAssistant("a2", "step two", stepIndex = 2),
            stepTool("t2", stepIndex = 2),
            stepTool("t3", stepIndex = 2),
        )
        val rows = buildTimelineRows(timeline, running = false)
        val headers = rows.filterIsInstance<TimelineRow.TurnDigestHeader>()
        assertEquals(1, headers.size)
        assertEquals(listOf("t2", "t3"), headers.single().tools.map { it.id })
        assertEquals(
            listOf("t2", "t3"),
            rows.filterIsInstance<TimelineRow.DigestTool>().map { it.tool.id },
        )
        // Step 1's lone tool stays standalone; only step 2's pair groups.
        assertEquals(
            listOf("tool-t1"),
            rows.filterIsInstance<TimelineRow.Entry>()
                .filter { it.entry is ChatTimelineItem.Tool }
                .map { it.key },
        )

        val sameStep = buildTimelineRows(
            listOf(
                stepUser(),
                stepAssistant("a3", "both", stepIndex = 1),
                stepTool("t4", stepIndex = 1),
                stepTool("t5", stepIndex = 1),
            ),
            running = false,
        )
        val sameHeaders = sameStep.filterIsInstance<TimelineRow.TurnDigestHeader>()
        assertEquals(1, sameHeaders.size)
        assertEquals(listOf("t4", "t5"), sameHeaders.single().tools.map { it.id })
    }

    @Test
    fun thinkingDoesNotMergeAcrossStepsAndSyntheticAttachesToCurrentStep() {
        val segments = mergeConsecutiveThinking(
            listOf(
                stepThinking("th1", "part one", stepIndex = 1),
                stepThinking("th2", "part two", stepIndex = 2),
            ),
        )
        assertEquals(2, segments.size)
        assertEquals(listOf("part one"), segments[0].thinkingParts)
        assertEquals(listOf("part two"), segments[1].thinkingParts)

        val turns = buildTurns(
            listOf(
                stepUser(),
                stepTool("t1", stepIndex = 1),
                stepThinking("th0", "synthetic", stepIndex = 0),
                stepTool("t2", stepIndex = 2),
            ),
            running = false,
        )
        val steps = turns.single().steps
        assertEquals(listOf(1, 2), steps.map { it.index })
        assertEquals(listOf("tool-t1", "th0"), steps[0].items.map { it.key })
        assertEquals(listOf("tool-t2"), steps[1].items.map { it.key })
    }

    @Test
    fun todoCoalescingStaysWithinOneStep() {
        val timeline = listOf(
            stepUser(),
            stepTool("todo1", stepIndex = 1, name = "todo"),
            stepTool("todo2", stepIndex = 2, name = "todo"),
        )
        val turns = buildTurns(timeline, running = false)
        assertEquals(listOf(1, 2), turns.single().steps.map { it.index })
        val toolIds = buildTimelineRows(turns, running = false)
            .filterIsInstance<TimelineRow.Entry>()
            .mapNotNull { (it.entry as? ChatTimelineItem.Tool)?.tool?.id }
        assertEquals(listOf("todo1", "todo2"), toolIds)
    }

    private fun feedTurn(
        turnId: String,
        userText: String,
        assistantText: String,
    ) = listOf(
        ChatTimelineItem.Message(
            ChatMessage(
                id = "u-$turnId", role = "user", text = userText,
                turnId = turnId, createdAt = 10L,
            ),
        ),
        ChatTimelineItem.Message(
            ChatMessage(
                id = "a-$turnId", role = "assistant", text = assistantText,
                turnId = turnId, createdAt = 20L,
            ),
        ),
    )

    @Test
    fun projectFeedStreamingReusesHistoricalTurnsAndRows() {
        val history = feedTurn("turn-1", "first", "done one")
        val user2 = ChatTimelineItem.Message(
            ChatMessage(
                id = "u-turn-2", role = "user", text = "second",
                turnId = "turn-2", createdAt = 30L,
            ),
        )
        fun assistant2(text: String) = ChatTimelineItem.Message(
            ChatMessage(
                id = "a-turn-2", role = "assistant", text = text,
                turnId = "turn-2", createdAt = 40L,
            ),
        )
        val first = projector.projectFeed(
            history + listOf(user2, assistant2("stream")),
            running = true,
        )
        val secondTimeline = history + listOf(user2, assistant2("stream more"))
        val second = projector.projectFeed(secondTimeline, running = true)

        assertEquals(2, second.turns.size)
        assertSame(first.turns[0], second.turns[0])
        assertSame(first.rows[0], second.rows[0])
        assertNotSame(first.turns[1], second.turns[1])
        val lastText = (second.rows.last() as? TimelineRow.Entry)
            ?.let { (it.entry as? ChatTimelineItem.Message)?.message?.text }
        assertEquals("stream more", lastText)
        assertEquals(buildTimelineRows(secondTimeline, running = true), second.rows)
    }

    @Test
    fun projectFeedSteerKeepsHistoryCachedAndProjectsSteerEntry() {
        val history = feedTurn("turn-1", "first", "done one")
        val turn2 = feedTurn("turn-2", "second", "working")
        val first = projector.projectFeed(history + turn2, running = true)
        val steer = ChatTimelineItem.Message(
            ChatMessage(
                id = "steer-1", role = "user", text = "also check docs",
                turnId = "turn-2", createdAt = 30L,
            ),
        )
        val updated = listOf(turn2[0]) + ChatTimelineItem.Message(
            ChatMessage(
                id = "a-turn-2", role = "assistant", text = "working on both",
                turnId = "turn-2", createdAt = 40L,
            ),
        ) + steer
        val secondTimeline = history + updated
        val second = projector.projectFeed(secondTimeline, running = true)

        assertEquals(2, second.turns.size)
        assertSame(first.turns[0], second.turns[0])
        assertSame(first.rows[0], second.rows[0])
        assertTrue(
            second.rows.filterIsInstance<TimelineRow.Entry>().any {
                (it.entry as? ChatTimelineItem.Message)?.message?.id == "steer-1"
            },
        )
        assertEquals(buildTimelineRows(secondTimeline, running = true), second.rows)
    }

    @Test
    fun projectFeedRewindInvalidatesStaleHistory() {
        val turn1 = feedTurn("turn-1", "first", "done one")
        val turn2 = feedTurn("turn-2", "second", "done two")
        val before = projector.projectFeed(turn1 + turn2, running = false)
        assertEquals(2, before.turns.size)

        val rewound = turn1
        val after = projector.projectFeed(rewound, running = false)
        assertEquals(1, after.turns.size)
        assertEquals("turn-1", after.turns.single().turnId)
        assertEquals(buildTimelineRows(rewound, running = false), after.rows)
        assertNotSame(before.turns[0], after.turns[0])
    }

    @Test
    fun projectFeedLateTurnSummaryInvalidatesHistoryAndUpdatesFooter() {
        val turn1 = feedTurn("turn-1", "first", "done one")
        val turn2 = feedTurn("turn-2", "second", "done two")
        val turn3 = listOf(
            ChatTimelineItem.Message(
                ChatMessage(
                    id = "u-turn-3", role = "user", text = "third",
                    turnId = "turn-3", createdAt = 50L,
                ),
            ),
            ChatTimelineItem.Message(
                ChatMessage(
                    id = "a-turn-3", role = "assistant", text = "working",
                    turnId = "turn-3", createdAt = 60L,
                ),
            ),
        )
        val timeline = turn1 + turn2 + turn3
        val before = projector.projectFeed(timeline, running = true)
        assertEquals(3, before.turns.size)

        val summary = UiTurnSummary(
            turnId = "turn-1",
            status = "completed",
            tokensIn = 111L,
            tokensOut = 22L,
            cacheReadTokens = 33L,
            durationMs = 44L,
            cost = 5.5,
            premiumRequests = 6L,
        )
        val after = projector.projectFeed(timeline, running = true, summaries = listOf(summary))
        assertEquals(111L, after.turns[0].summary?.tokensIn)
        assertEquals(22L, after.turns[0].summary?.tokensOut)
        assertEquals(33L, after.turns[0].summary?.cacheRead)
        assertNotSame(before.turns[0], after.turns[0])
        assertEquals(
            buildTimelineRows(timeline, running = true, summaries = listOf(summary)),
            after.rows,
        )

        val finished = projector.projectFeed(
            timeline,
            running = false,
            summaries = listOf(
                summary,
                UiTurnSummary(turnId = "turn-3", status = "completed", tokensIn = 77L),
            ),
        )
        assertEquals(111L, finished.turns.first().summary?.tokensIn)
        assertEquals(77L, finished.turns.last().summary?.tokensIn)
    }

    @Test
    fun projectFeedRunningFlagChangeInvalidatesHistoryCache() {
        val timeline = feedTurn("turn-1", "first", "done one") +
            feedTurn("turn-2", "second", "done two")
        val streaming = projector.projectFeed(timeline, running = true)
        val idle = projector.projectFeed(timeline, running = false)

        assertNotSame(streaming.turns[0], idle.turns[0])
        assertEquals(buildTimelineRows(timeline, running = false), idle.rows)
    }

    @Test
    fun cancelledNoticeWhoseReasonStartsWithInterruptedStaysCancelled() {
        val cancelled = projector.turnNotice(
            status = "cancelled", errorCode = null, errorMessage = null,
            reason = "interrupted by user", id = "c1", createdAt = 5L,
        )!!
        assertEquals("cancel", cancelled.role)
        assertNull(cancelled.customType)
        assertEquals("interrupted by user", cancelled.text)
        val rows = buildTimelineRows(
            timeline = turnWithAssistantTokens() + ChatTimelineItem.Message(cancelled),
            running = false,
            summaries = emptyList(),
        )
        assertEquals(
            ChatTurnOutcome.Cancelled,
            rows.filterIsInstance<TimelineRow.TurnFooter>().single().summary.outcome,
        )
    }

    @Test
    fun interruptedNoticeIsClassifiedByExplicitMarkerNotTextPrefix() {
        val interrupted = projector.turnNotice(
            status = "interrupted", errorCode = null, errorMessage = null,
            reason = "agent died", id = "i1", createdAt = 5L,
        )!!
        assertEquals("cancel", interrupted.role)
        assertEquals("interrupted", interrupted.customType)
        assertEquals("interrupted: agent died", interrupted.text)
        val rows = buildTimelineRows(
            timeline = turnWithAssistantTokens() + ChatTimelineItem.Message(interrupted),
            running = false,
            summaries = emptyList(),
        )
        assertEquals(
            ChatTurnOutcome.Interrupted,
            rows.filterIsInstance<TimelineRow.TurnFooter>().single().summary.outcome,
        )
    }

    @Test
    fun mapTimelineItemsInterruptedMarkerCarriesExplicitType() {
        val result = projector.mapTimelineItems(
            items = listOf(
                TimelineItem.Message(seq = 1, ts = 10, turnId = "t", role = "user", text = "hi"),
                TimelineItem.Message(seq = 2, ts = 11, turnId = "t", role = "assistant", text = "done"),
            ),
            interruptedTurns = listOf("t"),
        )
        val notices = result.timeline.filterIsInstance<ChatTimelineItem.Message>()
            .map { it.message }.filter { it.role == "cancel" }
        assertEquals(listOf("interrupted"), notices.map { it.customType })
        assertEquals(listOf("interrupted turn t (no turn.finished)"), notices.map { it.text })
    }
}
