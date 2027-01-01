package dev.aragent.agent

import dev.aragent.core.chatui.ChatTimelineItem
import org.junit.Assert.assertEquals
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
        val summary = buildTimelineRows(timeline, running = false, summaries = summaries)
            .filterIsInstance<TimelineRow.TurnFooter>()
            .single()
            .summary
        assertEquals(null, summary.tokensIn)
        assertEquals(null, summary.tokensOut)
        assertEquals(null, summary.cacheRead)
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
        val summary = buildTimelineRows(timeline, running = false)
            .filterIsInstance<TimelineRow.TurnFooter>()
            .single()
            .summary
        assertEquals(224L, summary.tokensIn)
        assertEquals(5632L, summary.cacheRead)
        assertEquals(199L, summary.tokensOut)
        assertEquals(989L, summary.generationMs)
        assertEquals(199L, summary.timedTokensOut)
        assertEquals(989L, summary.timedGenerationMs)
    }
}
