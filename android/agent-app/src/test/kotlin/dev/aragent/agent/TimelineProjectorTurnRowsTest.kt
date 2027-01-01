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
    fun footerCacheReadUsesLastAssistantRequest() {
        val timeline = listOf(
            stepUser(id = "u1", turnId = "turn-1"),
            stepAssistant("a1", "tool step", stepIndex = 1, turnId = "turn-1").copy(
                message = stepAssistant("a1", "tool step", stepIndex = 1, turnId = "turn-1")
                    .message.copy(cacheRead = 10L),
            ),
            stepTool("t1", stepIndex = 1, turnId = "turn-1"),
            stepAssistant("a2", "final", stepIndex = 2, turnId = "turn-1").copy(
                message = stepAssistant("a2", "final", stepIndex = 2, turnId = "turn-1")
                    .message.copy(cacheRead = 40L),
            ),
        )
        val summary = buildTimelineRows(timeline, running = false)
            .filterIsInstance<TimelineRow.TurnFooter>()
            .single()
            .summary
        assertEquals(40L, summary.cacheRead)
    }
}
