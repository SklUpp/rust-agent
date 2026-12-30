package dev.aragent.agent

import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ChatTurnOutcome
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class TimelineProjectorInterruptedTest {

    private val projector = testProjector()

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
