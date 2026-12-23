package dev.aragent.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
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
    fun switchWithoutCwdThenStateRefreshKeepsOldWorkspace() {
        val previous = temp.newFolder("previous")
        val target = temp.newFolder("target")
        val ownership = SessionOwnership()
        ownership.attribute("old-session", previous.canonicalPath)

        ownership.markUnattributed("new-session")
        assertEquals(
            previous.canonicalPath,
            sessionStateRecordPath(
                """{"ok":true,"sessionId":"new-session"}""",
                previous.canonicalPath,
            ),
        )
        assertFalse(
            ownership.record(
                workspacePath = previous.canonicalPath,
                sessionId = "new-session",
                explicitCwd = false,
            ),
        )
        assertEquals("old-session", ownership.sessionIdFor(previous.canonicalPath))

        ownership.attribute("new-session", target.canonicalPath)
        assertEquals("old-session", ownership.sessionIdFor(previous.canonicalPath))
        assertEquals("new-session", ownership.sessionIdFor(target.canonicalPath))
        assertFalse(ownership.isUnattributed("new-session"))
    }

    @Test
    fun inFlightTransitionBlocksImplicitStateRefresh() {
        val previous = temp.newFolder("previous")
        val target = temp.newFolder("target")
        val ownership = SessionOwnership()
        ownership.attribute("old-session", previous.canonicalPath)

        // sendCommand has gone out, but its RESPONSE has not been processed.
        ownership.beginTransition()
        assertTrue(ownership.hasPendingTransition())
        assertFalse(
            ownership.record(
                workspacePath = previous.canonicalPath,
                sessionId = "new-session",
                explicitCwd = false,
            ),
        )
        assertEquals("old-session", ownership.sessionIdFor(previous.canonicalPath))

        // RESPONSE arrives; cwd is absent, so the new id waits for activation.
        ownership.endTransition()
        assertFalse(ownership.hasPendingTransition())
        ownership.markUnattributed("new-session")
        assertFalse(
            ownership.record(previous.canonicalPath, "new-session", explicitCwd = false),
        )
        assertEquals("old-session", ownership.sessionIdFor(previous.canonicalPath))

        ownership.attribute("new-session", target.canonicalPath)
        assertEquals("old-session", ownership.sessionIdFor(previous.canonicalPath))
        assertEquals("new-session", ownership.sessionIdFor(target.canonicalPath))
    }

    @Test
    fun explicitCwdAttributesUnattributedSession() {
        val target = temp.newFolder("target")
        val ownership = SessionOwnership()
        ownership.markUnattributed("new-session")

        assertTrue(
            ownership.record(
                workspacePath = target.canonicalPath,
                sessionId = "new-session",
                explicitCwd = true,
            ),
        )
        assertEquals("new-session", ownership.sessionIdFor(target.canonicalPath))
        assertFalse(ownership.isUnattributed("new-session"))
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
