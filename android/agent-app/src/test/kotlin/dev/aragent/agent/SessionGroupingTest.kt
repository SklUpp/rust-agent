package dev.aragent.agent

import dev.aragent.core.chatui.ChatStatusKind
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionGroupingTest {

    private fun session(id: String, createdAt: Long, lastActivityAt: Long? = null) =
        UiSession(id = id, createdAt = createdAt, lastActivityAt = lastActivityAt)

    @Test
    fun currentSessionAloneInRightNowWhenActive() {
        val current = session("cur", createdAt = 1)
        val groups = groupSessionsForSheet(
            sessions = listOf(session("old", 10), current, session("new", 30)),
            currentSessionId = "cur",
            showCurrentInRightNow = true,
        )
        assertEquals(listOf("cur"), groups.rightNow.map { it.id })
        assertEquals(listOf("new", "old"), groups.recent.map { it.id })
        assertTrue(groups.earlier.isEmpty())
    }

    @Test
    fun idleCurrentSessionFallsBackIntoRecentByRecency() {
        val groups = groupSessionsForSheet(
            sessions = listOf(session("a", 10), session("cur", 20), session("b", 30, lastActivityAt = 5)),
            currentSessionId = "cur",
            showCurrentInRightNow = false,
        )
        assertTrue(groups.rightNow.isEmpty())
        assertEquals(listOf("cur", "a", "b"), groups.recent.map { it.id })
    }

    @Test
    fun recentCapsAtTwentyAndRestGoToEarlierNewestFirst() {
        val sessions = (1..25).map { session("s$it", createdAt = it.toLong()) }
        val groups = groupSessionsForSheet(sessions, currentSessionId = null, showCurrentInRightNow = false)
        assertEquals(20, groups.recent.size)
        assertEquals("s25", groups.recent.first().id)
        assertEquals(listOf("s5", "s4", "s3", "s2", "s1"), groups.earlier.map { it.id })
    }

    @Test
    fun statusKindMapsPendingToPausedAndDisconnectedToUnreachable() {
        val approval = UiApproval(requestId = "r1", tool = "bash", summary = "run it")
        assertEquals(
            ChatStatusKind.Paused,
            chatStatusKindFor(AgentChatUiState(connecting = false, connected = true, approval = approval)),
        )
        assertEquals(
            ChatStatusKind.Paused,
            chatStatusKindFor(AgentChatUiState(connecting = false, connected = true, pendingApprovals = listOf(approval))),
        )
        assertEquals(
            ChatStatusKind.Paused,
            chatStatusKindFor(AgentChatUiState(connecting = false, connected = true, ask = UiAsk(requestId = "q1"))),
        )
        assertEquals(
            ChatStatusKind.Unreachable,
            chatStatusKindFor(
                AgentChatUiState(connecting = false, connected = false, phase = UiPhase.Disconnected),
            ),
        )
        assertEquals(
            ChatStatusKind.Unreachable,
            chatStatusKindFor(AgentChatUiState(connecting = false, connected = false, phase = UiPhase.Error)),
        )
        assertEquals(
            ChatStatusKind.Working,
            chatStatusKindFor(AgentChatUiState(connecting = true, connected = false)),
        )
        assertEquals(
            ChatStatusKind.Working,
            chatStatusKindFor(AgentChatUiState(connecting = false, connected = true, running = true)),
        )
        assertEquals(
            ChatStatusKind.Ready,
            chatStatusKindFor(AgentChatUiState(connecting = false, connected = true)),
        )
        // Stopped: user-disconnected and not connected — wins over
        // Unreachable, but Paused/Working still outrank it.
        assertEquals(
            ChatStatusKind.Stopped,
            chatStatusKindFor(
                AgentChatUiState(connecting = false, connected = false, userStopped = true),
            ),
        )
        assertEquals(
            ChatStatusKind.Paused,
            chatStatusKindFor(
                AgentChatUiState(
                    connecting = false,
                    connected = false,
                    userStopped = true,
                    approval = approval,
                ),
            ),
        )
        assertEquals(
            ChatStatusKind.Working,
            chatStatusKindFor(
                AgentChatUiState(
                    connecting = false,
                    connected = false,
                    userStopped = true,
                    running = true,
                ),
            ),
        )
        // Once reconnected the marker is cleared / inapplicable: Ready.
        assertEquals(
            ChatStatusKind.Ready,
            chatStatusKindFor(
                AgentChatUiState(connecting = false, connected = true, userStopped = true),
            ),
        )
    }
}
