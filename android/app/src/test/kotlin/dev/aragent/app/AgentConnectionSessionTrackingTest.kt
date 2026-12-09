package dev.aragent.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class AgentConnectionSessionTrackingTest {

    @get:Rule
    val temp = TemporaryFolder()

    @Test
    fun crossCwdSwitchRecordsSessionUnderItsOwnWorkspace() {
        val previous = temp.newFolder("previous")
        val target = temp.newFolder("target")

        assertEquals(
            target.canonicalPath,
            sessionWorkspaceKey(
                command = "switch_session",
                dataCwd = target.absolutePath,
                activeWorkspacePath = previous.canonicalPath,
            ),
        )
    }

    @Test
    fun crossCwdForkRecordsSessionUnderItsOwnWorkspace() {
        val previous = temp.newFolder("previous")
        val target = temp.newFolder("target")

        val key = sessionWorkspaceKey("fork", target.absolutePath, previous.canonicalPath)

        assertEquals(target.canonicalPath, key)
    }

    @Test
    fun switchWithoutCwdDoesNotClobberActiveWorkspace() {
        val previous = temp.newFolder("previous")

        assertNull(
            sessionWorkspaceKey(
                command = "switch_session",
                dataCwd = null,
                activeWorkspacePath = previous.canonicalPath,
            ),
        )
    }

    @Test
    fun getStateAndBranchKeepActiveWorkspace() {
        val active = temp.newFolder("active")
        val activePath = active.canonicalPath

        assertEquals(activePath, sessionWorkspaceKey("get_state", null, activePath))
        assertEquals(activePath, sessionWorkspaceKey("branch", null, activePath))
    }

    @Test
    fun stateRefreshWithForeignCwdDoesNotClaimOldWorkspace() {
        val previous = temp.newFolder("previous")
        val target = temp.newFolder("target")
        val state = """{"ok":true,"sessionId":"foreign","cwd":"${target.absolutePath}"}"""

        val framePath = sessionWorkspaceKey(
            command = "switch_session",
            dataCwd = target.absolutePath,
            activeWorkspacePath = previous.canonicalPath,
        )
        val refreshPath = sessionStateRecordPath(state, previous.canonicalPath)

        assertEquals(target.canonicalPath, framePath)
        assertEquals(target.canonicalPath, refreshPath)
        assertNotEquals(previous.canonicalPath, refreshPath)
    }

    @Test
    fun stateRefreshWithoutCwdKeepsActiveWorkspace() {
        val active = temp.newFolder("active")
        val state = """{"ok":true,"sessionId":"active-session"}"""

        assertEquals(
            active.canonicalPath,
            sessionStateRecordPath(state, active.canonicalPath),
        )
    }

    @Test
    fun blankCwdIsTreatedAsUnknown() {
        val active = temp.newFolder("active")

        assertNull(sessionWorkspaceKey("new_session", "  ", active.canonicalPath))
    }

}
