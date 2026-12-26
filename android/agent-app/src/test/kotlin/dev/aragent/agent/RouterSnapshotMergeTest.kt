package dev.aragent.agent

import dev.aragent.core.routerui.RouterErrorCodes
import dev.aragent.core.routerui.RouterStatusSnapshot
import dev.aragent.core.routerui.RouterUiState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class RouterSnapshotMergeTest {

    private fun snapshot(status: String) = RouterStatusSnapshot(
        status = status,
        baseUrl = if (status == "running") "http://127.0.0.1:8299" else null,
        panelUrl = null,
        callbackPorts = emptyList(),
    )

    private fun stateWith(error: String?) = AgentChatUiState(
        router = RouterUiState(error = error),
    )

    @Test
    fun runningSnapshotClearsStartFailureButKeepsOthers() {
        val cleared = mergeRouterSnapshot(stateWith(RouterErrorCodes.START_FAILED), snapshot("running"))
        assertNull(cleared.router.error)
        assertEquals("running", cleared.router.status)
        assertEquals(AGENT_ROUTER_PORT, cleared.router.expectedPort)

        val kept = mergeRouterSnapshot(stateWith(RouterErrorCodes.START_FAILED), snapshot("stopped"))
        assertEquals(RouterErrorCodes.START_FAILED, kept.router.error)

        val unavailable = mergeRouterSnapshot(stateWith(RouterErrorCodes.UNAVAILABLE), snapshot("running"))
        assertEquals(RouterErrorCodes.UNAVAILABLE, unavailable.router.error)
    }

    @Test
    fun stoppedSnapshotClearsStopFailureButRunningKeepsIt() {
        val cleared = mergeRouterSnapshot(stateWith(RouterErrorCodes.STOP_FAILED), snapshot("stopped"))
        assertNull(cleared.router.error)

        val kept = mergeRouterSnapshot(stateWith(RouterErrorCodes.STOP_FAILED), snapshot("running"))
        assertEquals(RouterErrorCodes.STOP_FAILED, kept.router.error)
    }

    @Test
    fun parseRouterSnapshotRejectsMalformedInput() {
        assertNull(parseRouterSnapshot("not json"))
        assertNull(parseRouterSnapshot(""))
    }
}
