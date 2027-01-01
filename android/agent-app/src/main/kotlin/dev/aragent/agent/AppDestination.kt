package dev.aragent.agent

/** The one exclusive full-screen destination above chat; sheets and the
 *  drawer remain local UI state in composition. */
sealed interface AppDestination {
    data object Chat : AppDestination
    data object Sessions : AppDestination
    data object Providers : AppDestination
    data object Diagnostics : AppDestination
    data object Files : AppDestination
    data object Mcp : AppDestination
}

/** Leaves [AppDestination.Sessions] for chat; any other destination
 *  (notably [AppDestination.Providers]) is preserved unchanged. */
internal fun AgentChatUiState.dismissSessionsDestination(): AgentChatUiState =
    if (destination == AppDestination.Sessions) {
        copy(destination = AppDestination.Chat)
    } else {
        this
    }

/** Leaves [AppDestination.Providers] for chat; any other destination
 *  is preserved unchanged. */
internal fun AgentChatUiState.dismissProvidersDestination(): AgentChatUiState =
    if (destination == AppDestination.Providers) {
        copy(destination = AppDestination.Chat)
    } else {
        this
    }

/** Leaves [AppDestination.Diagnostics] for chat; any other destination
 *  is preserved unchanged. */
internal fun AgentChatUiState.dismissDiagnosticsDestination(): AgentChatUiState =
    if (destination == AppDestination.Diagnostics) {
        copy(destination = AppDestination.Chat)
    } else {
        this
    }

/** Leaves [AppDestination.Files] for chat; any other destination is
 *  preserved unchanged. */
internal fun AgentChatUiState.dismissFilesDestination(): AgentChatUiState =
    if (destination == AppDestination.Files) {
        copy(destination = AppDestination.Chat)
    } else {
        this
    }

/** Leaves [AppDestination.Mcp] for chat; any other destination is
 *  preserved unchanged. */
internal fun AgentChatUiState.dismissMcpDestination(): AgentChatUiState =
    if (destination == AppDestination.Mcp) {
        copy(destination = AppDestination.Chat)
    } else {
        this
    }

internal fun canNavigateToSessions(state: AgentChatUiState): Boolean =
    !state.connecting && !state.running && !state.sessionBusy

internal fun canNavigateToProviders(state: AgentChatUiState): Boolean =
    state.connected && canNavigateToSessions(state)

internal fun canNavigateToMcp(state: AgentChatUiState): Boolean =
    state.connected && canNavigateToSessions(state)
