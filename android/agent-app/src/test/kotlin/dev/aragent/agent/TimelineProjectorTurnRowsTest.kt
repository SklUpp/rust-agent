package dev.aragent.agent

import dev.aragent.core.chatui.ChatTimelineItem
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TimelineProjectorTurnRowsTest {

    @Test
    fun separateTurnIdsSplitTurnsAndRenderSingleToolsStandalone() {
        val timeline = listOf(
            stepUser(id = "u1", turnId = "turn-1"),
            stepAssistant("a1", "first", stepIndex = 1, turnId = "turn-1"),
            stepTool("t1", stepIndex = 1, turnId = "turn-1"),
            stepUser(id = "u2", turnId = "turn-2"),
            stepAssistant("a2", "second", stepIndex = 1, turnId = "turn-2"),
            stepTool("t2", stepIndex = 1, turnId = "turn-2"),
        )
        val turns = buildTurns(timeline, running = false)
        assertEquals(listOf("turn-1", "turn-2"), turns.map { it.turnId })
        assertEquals(
            listOf(listOf("t1"), listOf("t2")),
            turns.map { turn ->
                turn.steps.flatMap { step ->
                    step.items.filterIsInstance<ChatTimelineItem.Tool>().map { it.tool.id }
                }
            },
        )
        val rows = buildTimelineRows(timeline, running = false)
        assertTrue(rows.none { it is TimelineRow.TurnDigestHeader || it is TimelineRow.DigestTool })
        assertEquals(
            listOf("t1", "t2"),
            rows.filterIsInstance<TimelineRow.Entry>()
                .mapNotNull { (it.entry as? ChatTimelineItem.Tool)?.tool?.id },
        )
        assertEquals(2, rows.count { it is TimelineRow.TurnFooter })
    }

    @Test
    fun footerDoesNotBackfillMissingLastRequestUsageFromAggregate() {
        val timeline = listOf(
            stepUser(id = "u1", turnId = "turn-1"),
            stepAssistant("a1", "step", stepIndex = 1, turnId = "turn-1").copy(
                message = stepAssistant("a1", "step", stepIndex = 1, turnId = "turn-1")
                    .message.copy(tokensIn = 5054L, cacheRead = 0L, tokensOut = 117L),
            ),
            stepTool("t1", stepIndex = 1, turnId = "turn-1"),
            stepAssistant("a2", "failed step", stepIndex = 2, turnId = "turn-1"),
        )
        val summaries = listOf(
            UiTurnSummary(
                turnId = "turn-1",
                status = "completed",
                tokensIn = 5906L,
                tokensOut = 397L,
                cacheReadTokens = 10752L,
            ),
        )
        val footers = buildTimelineRows(timeline, running = false, summaries = summaries)
            .filterIsInstance<TimelineRow.TurnFooter>()
        assertEquals(2, footers.size)
        assertEquals(5054L, footers[0].summary.tokensIn)
        assertEquals(117L, footers[0].summary.tokensOut)
        assertEquals(0L, footers[0].summary.cacheRead)
        assertNull(footers[1].summary.tokensIn)
        assertNull(footers[1].summary.tokensOut)
        assertNull(footers[1].summary.cacheRead)
    }

    @Test
    fun hiddenUsageOnlyAssistantStepStillKeepsFooterOnLastRequest() {
        val mapped = testProjector().mapTimelineItems(
            items = listOf(
                TimelineItem.Message(seq = 1, ts = 10, turnId = "t", role = "user", text = "go"),
                TimelineItem.Message(
                    seq = 2, ts = 11, turnId = "t", role = "assistant", text = "",
                    stepIndex = 1, usage = ModelUsage(5054L, 117L, 0L),
                ),
                TimelineItem.Tool(
                    seq = 3, ts = 12, turnId = "t", callId = "c1", name = "bash",
                    ok = true, finished = true, content = "done",
                ),
                TimelineItem.Message(
                    seq = 4, ts = 13, turnId = "t", role = "assistant", text = "final",
                    stepIndex = 2, usage = ModelUsage(224L, 199L, 5632L),
                ),
            ),
            interruptedTurns = emptyList(),
        )
        assertEquals(2, mapped.timeline.count {
            it is ChatTimelineItem.Message && it.message.role == "assistant"
        })
        val footers = buildTimelineRows(
            mapped.timeline,
            running = false,
            summaries = listOf(
                UiTurnSummary("t", status = "completed", tokensIn = 5278L, tokensOut = 316L, cacheReadTokens = 5632L),
            ),
        ).filterIsInstance<TimelineRow.TurnFooter>()
        assertEquals(2, footers.size)
        assertEquals(5054L, footers[0].summary.tokensIn)
        assertEquals(0L, footers[0].summary.cacheRead)
        assertEquals(117L, footers[0].summary.tokensOut)
        assertEquals(224L, footers[1].summary.tokensIn)
        assertEquals(5632L, footers[1].summary.cacheRead)
        assertEquals(199L, footers[1].summary.tokensOut)
    }

    @Test
    fun twoTimedTurnsKeepFootersBetweenTheirMessages() {
        val timeline = listOf(
            stepUser(id = "u1", turnId = "turn-1"),
            stepAssistant("a1", "first", stepIndex = 1, turnId = "turn-1"),
            stepUser(id = "u2", turnId = "turn-2"),
            stepAssistant("a2", "second", stepIndex = 1, turnId = "turn-2"),
        ).map { item ->
            if (item is ChatTimelineItem.Message) {
                ChatTimelineItem.Message(item.message.copy(createdAt = 1000L))
            } else {
                item
            }
        }
        val summaries = listOf(
            UiTurnSummary(turnId = "turn-1", status = "completed", startedAt = 1000L, finishedAt = 2000L),
            UiTurnSummary(turnId = "turn-2", status = "completed", startedAt = 3000L, finishedAt = 4000L),
        )
        val rows = buildTimelineRows(timeline, running = false, summaries = summaries)
        val order = rows.map { row ->
            when (row) {
                is TimelineRow.TurnFooter -> "footer:${row.summary.turnId}:${row.summary.finishedAt}"
                is TimelineRow.Entry -> row.key
                else -> row.key
            }
        }
        assertEquals(listOf("u1", "a1", "footer:turn-1:2000", "u2", "a2", "footer:turn-2:4000"), order)
    }

    @Test
    fun footerUsesLastAssistantRequestMetricsForMultiStepTurn() {
        // Owner session: uncached input rises to ~5k in step 1 then
        // each later request is mostly cache-read. The footer must
        // describe the last request (224 in / 5632 cache / 199 out),
        // never a sum of uncached input next to the last cache read.
        val timeline = listOf(
            stepUser(id = "u1", turnId = "turn-1"),
            stepAssistant("a1", "tool step", stepIndex = 1, turnId = "turn-1").copy(
                message = stepAssistant("a1", "tool step", stepIndex = 1, turnId = "turn-1")
                    .message.copy(tokensIn = 5054L, cacheRead = 0L, tokensOut = 117L, generationMs = 422L),
            ),
            stepTool("t1", stepIndex = 1, turnId = "turn-1"),
            stepAssistant("a2", "second", stepIndex = 2, turnId = "turn-1").copy(
                message = stepAssistant("a2", "second", stepIndex = 2, turnId = "turn-1")
                    .message.copy(tokensIn = 628L, cacheRead = 5120L, tokensOut = 81L, generationMs = 417L),
            ),
            stepTool("t2", stepIndex = 2, turnId = "turn-1"),
            stepAssistant("a3", "final", stepIndex = 3, turnId = "turn-1").copy(
                message = stepAssistant("a3", "final", stepIndex = 3, turnId = "turn-1")
                    .message.copy(tokensIn = 224L, cacheRead = 5632L, tokensOut = 199L, generationMs = 989L),
            ),
        )
        val footers = buildTimelineRows(timeline, running = false)
            .filterIsInstance<TimelineRow.TurnFooter>()
        assertEquals(3, footers.size)
        assertEquals(5054L, footers[0].summary.tokensIn)
        assertEquals(0L, footers[0].summary.cacheRead)
        assertEquals(117L, footers[0].summary.tokensOut)
        assertEquals(422L, footers[0].summary.generationMs)
        assertEquals(628L, footers[1].summary.tokensIn)
        assertEquals(5120L, footers[1].summary.cacheRead)
        assertEquals(81L, footers[1].summary.tokensOut)
        assertEquals(417L, footers[1].summary.generationMs)
        assertEquals(224L, footers[2].summary.tokensIn)
        assertEquals(5632L, footers[2].summary.cacheRead)
        assertEquals(199L, footers[2].summary.tokensOut)
        assertEquals(989L, footers[2].summary.generationMs)
        assertEquals(199L, footers[2].summary.timedTokensOut)
        assertEquals(989L, footers[2].summary.timedGenerationMs)
    }

    @Test
    fun identicalToolsInSeparateModelRequestsAreSeparatedByFooters() {
        val timeline = listOf(
            stepUser(id = "u1", turnId = "turn-1"),
            stepAssistant("a1", "first", stepIndex = 1, turnId = "turn-1"),
            stepTool("t1", stepIndex = 1, turnId = "turn-1", name = "read"),
            stepAssistant("a2", "second", stepIndex = 2, turnId = "turn-1"),
            stepTool("t2", stepIndex = 2, turnId = "turn-1", name = "read"),
        )
        val rows = buildTimelineRows(timeline, running = false)
        val order = rows.mapNotNull { row ->
            when (row) {
                is TimelineRow.TurnFooter -> "footer"
                is TimelineRow.Entry -> when (val entry = row.entry) {
                    is ChatTimelineItem.Message -> entry.message.id
                    is ChatTimelineItem.Tool -> entry.tool.id
                    else -> entry.key
                }
                else -> null
            }
        }
        assertEquals(
            listOf("u1", "a1", "t1", "footer", "a2", "t2", "footer"),
            order,
        )
    }

    @Test
    fun parallelToolsInOneModelRequestShareOneFooter() {
        val timeline = listOf(
            stepUser(id = "u1", turnId = "turn-1"),
            stepAssistant("a1", "read both", stepIndex = 1, turnId = "turn-1"),
            stepTool("t1", stepIndex = 1, turnId = "turn-1", name = "read"),
            stepTool("t2", stepIndex = 1, turnId = "turn-1", name = "read"),
        )
        val rows = buildTimelineRows(timeline, running = false)
        assertEquals(1, rows.count { it is TimelineRow.TurnFooter })
        val header = rows.filterIsInstance<TimelineRow.TurnDigestHeader>().single()
        assertEquals(listOf("t1", "t2"), header.tools.map { it.id })
        val lastToolIndex = rows.indexOfLast { it is TimelineRow.DigestTool }
        val footerIndex = rows.indexOfFirst { it is TimelineRow.TurnFooter }
        assertTrue(footerIndex > lastToolIndex)
    }

    @Test
    fun toolOnlyStepsStillCloseWithFooters() {
        val timeline = listOf(
            stepUser(id = "u1", turnId = "turn-1"),
            stepTool("t1", stepIndex = 1, turnId = "turn-1", name = "read"),
            stepTool("t2", stepIndex = 2, turnId = "turn-1", name = "read"),
        )
        val rows = buildTimelineRows(timeline, running = false)
        val order = rows.mapNotNull { row ->
            when (row) {
                is TimelineRow.TurnFooter -> "footer"
                is TimelineRow.Entry -> when (val entry = row.entry) {
                    is ChatTimelineItem.Message -> entry.message.id
                    is ChatTimelineItem.Tool -> entry.tool.id
                    else -> entry.key
                }
                else -> null
            }
        }
        assertEquals(listOf("u1", "t1", "footer", "t2", "footer"), order)
    }

    @Test
    fun usageBearingEmptyAssistantStepsStillCloseWithFooters() {
        val timeline = listOf(
            stepUser(id = "u1", turnId = "turn-1"),
            stepAssistant("a1", text = "", stepIndex = 1, turnId = "turn-1").copy(
                message = stepAssistant("a1", text = "", stepIndex = 1, turnId = "turn-1")
                    .message.copy(tokensIn = 10L),
            ),
            stepAssistant("a2", text = "", stepIndex = 2, turnId = "turn-1").copy(
                message = stepAssistant("a2", text = "", stepIndex = 2, turnId = "turn-1")
                    .message.copy(tokensIn = 20L),
            ),
        )
        val rows = buildTimelineRows(timeline, running = false)
        val footers = rows.filterIsInstance<TimelineRow.TurnFooter>()
        assertEquals(2, footers.size)
        assertEquals(listOf(10L, 20L), footers.map { it.summary.tokensIn })
    }

    @Test
    fun subagentProgressLinesReplaceShortIdWithArrivalTime() {
        val text = formatSubagentProgressLines(
            "[a1b2c3d4] read src/main.rs\n[b2c3d4e5] grep TODO\n",
            timeMs = 1_000_000L,
        )
        assertTrue(text.isNotBlank())
        assertTrue(!text.contains("a1b2c3d4") && !text.contains("b2c3d4e5"))
        val lines = text.trimEnd('\n').lines()
        assertEquals(2, lines.size)
        assertTrue(lines.all { Regex("""^\[\d\d:\d\d:\d\d] .+$""").matches(it) })
        assertEquals(text, formatSubagentProgressLines(text, timeMs = 2_000_000L))
    }
}
