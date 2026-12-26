package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class AppDestinationTest {

    @Test
    fun defaultDestinationIsChat() {
        assertEquals(AppDestination.Chat, AgentChatUiState().destination)
    }

    @Test
    fun dismissSessionsOnlyLeavesSessions() {
        val sessions = AgentChatUiState(destination = AppDestination.Sessions)
        assertEquals(AppDestination.Chat, sessions.dismissSessionsDestination().destination)

        val chat = AgentChatUiState(destination = AppDestination.Chat)
        assertSame(chat, chat.dismissSessionsDestination())

        val providers = AgentChatUiState(destination = AppDestination.Providers)
        assertSame(providers, providers.dismissSessionsDestination())
    }

    @Test
    fun dismissProvidersOnlyLeavesProviders() {
        val providers = AgentChatUiState(destination = AppDestination.Providers)
        assertEquals(AppDestination.Chat, providers.dismissProvidersDestination().destination)

        val sessions = AgentChatUiState(destination = AppDestination.Sessions)
        assertSame(sessions, sessions.dismissProvidersDestination())

        val chat = AgentChatUiState(destination = AppDestination.Chat)
        assertSame(chat, chat.dismissProvidersDestination())
    }

    @Test
    fun sessionsGuardMatchesLegacyGuards() {
        val idle = AgentChatUiState(connecting = false)
        assertTrue(canNavigateToSessions(idle))
        // Legacy openSessions had no connected requirement.
        assertTrue(canNavigateToSessions(idle.copy(connected = false)))
        assertFalse(canNavigateToSessions(idle.copy(connecting = true)))
        assertFalse(canNavigateToSessions(idle.copy(running = true)))
        assertFalse(canNavigateToSessions(idle.copy(sessionBusy = true)))
    }

    @Test
    fun providersGuardMatchesLegacyGuards() {
        val idleConnected = AgentChatUiState(connecting = false, connected = true)
        assertTrue(canNavigateToProviders(idleConnected))
        assertFalse(canNavigateToProviders(idleConnected.copy(connected = false)))
        assertFalse(canNavigateToProviders(idleConnected.copy(connecting = true)))
        assertFalse(canNavigateToProviders(idleConnected.copy(running = true)))
        assertFalse(canNavigateToProviders(idleConnected.copy(sessionBusy = true)))
    }
}
