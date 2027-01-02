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

    private val projector = testProjector()

    @Test
    fun mapTimelineItemsProjectsRowsAndWatermark() {
        val result = projector.mapTimelineItems(
            items = listOf(
                TimelineItem.Message(seq = 1, ts = 10, turnId = "t", role = "user", text = "hi"),
                // Blank usage-less assistant: a failed/empty attempt, not
                // a model-returned step (seq still advances watermark).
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
        assertEquals("100 → 40", texts[2].text)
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
            "100 → 40",
            projector.compactionNote(100, 40, id = "c", createdAt = 1L).text,
        )
        assertEquals(
            "",
            projector.compactionNote(null, 40, id = "c", createdAt = 1L).text,
        )
        assertEquals(
            "",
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
        // Cache read is the last request's value (local 30), never the
        // engine summary's aggregate (0 here).
        assertEquals(30L, summary.cacheRead)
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
        // Backend wins for aggregate fields, but cache read stays the
        // last request's value (30), not the backend aggregate 777.
        assertEquals(30L, summary.cacheRead)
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

    @Test
    fun adjacentStepsWithSingleToolsStayStandaloneInTheirSteps() {
        // Lone tools in adjacent steps are separate standalone cards,
        // never glued into one cross-step list.
        val timeline = listOf(
            stepUser(),
            stepAssistant("a1", "first step", stepIndex = 1),
            stepTool("t1", stepIndex = 1),
            stepAssistant("a2", "second step", stepIndex = 2),
            stepTool("t2", stepIndex = 2),
        )
        val rows = buildTimelineRows(timeline, running = false)
        assertTrue(rows.none { it is TimelineRow.TurnDigestHeader || it is TimelineRow.DigestTool })
        val toolEntries = rows.filterIsInstance<TimelineRow.Entry>()
            .mapNotNull { (it.entry as? ChatTimelineItem.Tool)?.tool?.id }
        assertEquals(listOf("t1", "t2"), toolEntries)
        val turn = buildTurns(timeline, running = false).single()
        assertEquals("u1", turn.userMessage?.id)
        assertEquals(listOf(1, 2), turn.steps.map { it.index })
        assertEquals(listOf("turn-1#1", "turn-1#2"), turn.steps.map { it.key })
    }

    @Test
    fun toolsDigestOnlyWithinSameStepAndSingleStepToolStaysStandalone() {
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
        assertEquals("t2", headers.single().turnKey)
        assertEquals(listOf("t2", "t3"), headers.single().tools.map { it.id })
        assertEquals(
            listOf("t2", "t3"),
            rows.filterIsInstance<TimelineRow.DigestTool>().map { it.tool.id },
        )
        assertEquals(
            listOf("t1"),
            rows.filterIsInstance<TimelineRow.Entry>()
                .mapNotNull { (it.entry as? ChatTimelineItem.Tool)?.tool?.id },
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
        val rows = buildTimelineRows(turns, running = false)
        val toolIds = rows.filterIsInstance<TimelineRow.Entry>()
            .mapNotNull { (it.entry as? ChatTimelineItem.Tool)?.tool?.id }
        assertEquals(listOf("todo1", "todo2"), toolIds)
        assertTrue(rows.none { it is TimelineRow.TurnDigestHeader || it is TimelineRow.DigestTool })
    }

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
        // feedTurn carries no per-request cache read, so the backend turn
        // aggregate (33) must not leak into the footer.
        assertNull(after.turns[0].summary?.cacheRead)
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
    fun mapTimelineItemsReplacesRepeatedToolInPlace() {
        val result = projector.mapTimelineItems(
            items = listOf(
                TimelineItem.Tool(
                    seq = 1, ts = 10, turnId = "t", callId = "c1", name = "bash",
                    ok = true, finished = true, content = "first",
                ),
                TimelineItem.Message(seq = 2, ts = 11, turnId = "t", role = "user", text = "mid"),
                TimelineItem.Tool(
                    seq = 3, ts = 12, turnId = "t", callId = "c1", name = "bash",
                    ok = true, finished = true, content = "second",
                ),
                TimelineItem.Tool(
                    seq = 4, ts = 13, turnId = "t", callId = "c2", name = "read",
                    ok = true, finished = true, content = "other",
                ),
            ),
            interruptedTurns = emptyList(),
        )
        assertEquals(3, result.timeline.size)
        val replaced = (result.timeline[0] as ChatTimelineItem.Tool).tool
        assertEquals("c1", replaced.id)
        assertEquals("second", replaced.output)
        assertEquals("user", (result.timeline[1] as ChatTimelineItem.Message).message.role)
        assertEquals("c2", (result.timeline[2] as ChatTimelineItem.Tool).tool.id)
    }


    @Test
    fun mergedThinkingSumsGenerationMs() {
        val segments = mergeConsecutiveThinking(
            listOf(
                ChatTimelineItem.Message(
                    ChatMessage(
                        id = "th1", role = "assistant", text = "", thinking = "one",
                        generationMs = 120L,
                    ),
                ),
                ChatTimelineItem.Message(
                    ChatMessage(
                        id = "th2", role = "assistant", text = "", thinking = "two",
                        generationMs = 80L,
                    ),
                ),
            ),
        )
        assertEquals(1, segments.size)
        val message = (segments.single().entry as ChatTimelineItem.Message).message
        assertEquals(200L, message.generationMs)
    }
}
