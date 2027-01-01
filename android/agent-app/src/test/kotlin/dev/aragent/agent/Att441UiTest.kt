package dev.aragent.agent

import dev.aragent.core.chatui.ChatTurnSummary
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class Att441UiTest {

    private fun footer(turnId: String): TimelineRow.TurnFooter =
        TimelineRow.TurnFooter(
            lastEntryKey = "entry-$turnId",
            summary = ChatTurnSummary(turnId = turnId),
        )

    @Test
    fun validAnchorWinsOverLastFooter() {
        val rows = listOf<TimelineRow>(footer("t1"), footer("t2"))
        assertEquals("t1", resolveBadgeAnchorTurnId("t1", rows))
    }

    @Test
    fun staleAnchorFallsBackToLastVisibleFooter() {
        val rows = listOf<TimelineRow>(footer("t1"), footer("t2"))
        assertEquals("t2", resolveBadgeAnchorTurnId("gone", rows))
        assertEquals("t2", resolveBadgeAnchorTurnId(null, rows))
        assertEquals("t2", resolveBadgeAnchorTurnId("  ", rows))
    }

    @Test
    fun blankTurnIdFootersNeverAnchor() {
        val rows = listOf<TimelineRow>(footer("t1"), footer(""))
        assertEquals("t1", resolveBadgeAnchorTurnId(null, rows))
        assertNull(resolveBadgeAnchorTurnId("", listOf(footer(""))))
    }

    @Test
    fun emptyRowListResolvesToNull() {
        assertNull(resolveBadgeAnchorTurnId("t1", emptyList()))
        assertNull(resolveBadgeAnchorTurnId(null, emptyList()))
    }
}
