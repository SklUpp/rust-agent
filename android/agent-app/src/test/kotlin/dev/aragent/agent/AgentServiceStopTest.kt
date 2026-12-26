package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * Notification-stop routing for [AgentService]. There is no Service
 * test harness on the unit-test classpath (no Robolectric or
 * instrumentation dependency), so this pins the pure decision seam
 * [agentServiceStartDecision] that `onStartCommand` routes through:
 * StopAgent shuts the native runtime down, drops the foreground
 * notification, and exits the `:server` process, after which the
 * UI-side binder disconnect surfaces Stopped/Disconnected — those
 * Android effects themselves are not unit-testable here.
 */
class AgentServiceStopTest {

    @Test
    fun stopActionRoutesToStopAgent() {
        assertEquals(
            AgentServiceStartDecision.StopAgent,
            agentServiceStartDecision(AGENT_SERVICE_ACTION_STOP, hasIntent = true),
        )
        // The literal is the wire contract shared with the
        // foreground-notification PendingIntent built in AgentService.
        assertEquals("dev.aragent.agent.action.STOP_AGENT", AGENT_SERVICE_ACTION_STOP)
    }

    @Test
    fun nullIntentStopsSelfOnly() {
        assertEquals(
            AgentServiceStartDecision.StopSelfOnly,
            agentServiceStartDecision(action = null, hasIntent = false),
        )
        // No intent means no action can ride along; self-stop wins.
        assertEquals(
            AgentServiceStartDecision.StopSelfOnly,
            agentServiceStartDecision(AGENT_SERVICE_ACTION_STOP, hasIntent = false),
        )
    }

    @Test
    fun ordinaryStartShowsForeground() {
        assertEquals(
            AgentServiceStartDecision.StartForeground,
            agentServiceStartDecision(action = null, hasIntent = true),
        )
        assertEquals(
            AgentServiceStartDecision.StartForeground,
            agentServiceStartDecision("dev.aragent.agent.action.START", hasIntent = true),
        )
    }
}
