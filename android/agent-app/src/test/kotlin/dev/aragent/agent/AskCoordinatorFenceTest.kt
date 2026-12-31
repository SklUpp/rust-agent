package dev.aragent.agent

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class AskCoordinatorFenceTest {
    @Test
    fun approvalRespondTimesOutAt15sAndLateReplyCannotAdvanceQueue() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val gate = CompletableDeferred<JsonObject>()
        val resolved = mutableListOf<UiApproval>()
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { method, _ ->
                if (method == "approval.respond") gate.await() else okResponse()
            },
            responseError = { "err" },
            responseErrorCode = { null },
            toolArgs = { "" },
            onApprovalResolved = { resolved += it },
        )
        coordinator.onApprovalRequested(approvalEvent("a1"))
        coordinator.onApprovalRequested(approvalEvent("a2"))
        coordinator.respondApproval(ApprovalChoice.ALLOW)
        runCurrent()
        assertTrue(state.value.approvalSubmitting)

        // Not yet at the fence: still submitting.
        advanceTimeBy(14_999)
        runCurrent()
        assertTrue(state.value.approvalSubmitting)

        // Fence fires at 15s: submitting cleared, error surfaced, queue
        // kept (no optimistic advance without an authoritative reply).
        advanceTimeBy(2)
        runCurrent()
        assertFalse(state.value.approvalSubmitting)
        assertNotNull(state.value.error)
        assertEquals(listOf("a1", "a2"), state.value.pendingApprovals.map { it.requestId })
        assertEquals("a1", state.value.approval?.requestId)

        // Late reply from the blocked Binder call lands after the fence:
        // stale attempt is ignored — queue untouched, no receipt.
        gate.complete(okResponse())
        runCurrent()
        assertEquals(listOf("a1", "a2"), state.value.pendingApprovals.map { it.requestId })
        assertEquals("a1", state.value.approval?.requestId)
        assertTrue(resolved.isEmpty())

        // A fresh respond claims a new attempt token and still resolves.
        coordinator.respondApproval(ApprovalChoice.ALLOW)
        runCurrent()
        assertEquals("a2", state.value.approval?.requestId)
        assertEquals(listOf("a2"), state.value.pendingApprovals.map { it.requestId })
        assertEquals(listOf("a1"), resolved.map { it.requestId })
    }

    @Test
    fun approvalTimeoutReconcilesViaStatusProbeWhenGateGone() = runTest {
        val state = MutableStateFlow(AgentChatUiState(sessionId = "s1"))
        val gate = CompletableDeferred<JsonObject>()
        val resolved = mutableListOf<UiApproval>()
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { method, _ ->
                when (method) {
                    "approval.respond" -> gate.await()
                    // Engine answered: running with no pending gates.
                    "session.status" -> statusResponse(running = true)
                    else -> okResponse()
                }
            },
            responseError = { "err" },
            responseErrorCode = { null },
            toolArgs = { "" },
            onApprovalResolved = { resolved += it },
        )
        coordinator.onApprovalRequested(approvalEvent("a1"))
        coordinator.onApprovalRequested(approvalEvent("a2"))
        coordinator.respondApproval(ApprovalChoice.ALLOW)
        runCurrent()
        advanceTimeBy(15_001)
        runCurrent()

        assertEquals("a2", state.value.approval?.requestId)
        assertEquals(listOf("a2"), state.value.pendingApprovals.map { it.requestId })
        assertNull(state.value.error)
        assertEquals(listOf("a1"), resolved.map { it.requestId })
    }

    @Test
    fun askRespondTimeoutRestoresPromptAndIgnoresLateReply() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val gate = CompletableDeferred<JsonObject>()
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { method, _ ->
                if (method == "ask.respond") gate.await() else okResponse()
            },
            responseError = { "err" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.onAskRequested(askEvent("q1"))
        coordinator.respondAsk(emptyList(), cancelled = true)
        runCurrent()
        // Optimistic clear hides the card while the reply is in flight.
        assertNull(state.value.ask)

        advanceTimeBy(15_001)
        runCurrent()
        // Fence: prompt restored and error surfaced.
        assertEquals("q1", state.value.ask?.requestId)
        assertEquals(listOf("q1"), state.value.pendingAsks.map { it.requestId })
        assertNotNull(state.value.error)

        // Late reply from the blocked Binder call: stale attempt ignored,
        // the restored prompt stays put.
        gate.complete(okResponse())
        runCurrent()
        assertEquals("q1", state.value.ask?.requestId)
        assertNotNull(state.value.error)
    }

    @Test
    fun askTimeoutReconcileDropsRestoredPromptWhenProbeShowsGateGone() = runTest {
        val state = MutableStateFlow(AgentChatUiState(sessionId = "s1"))
        val gate = CompletableDeferred<JsonObject>()
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { method, _ ->
                when (method) {
                    "ask.respond" -> gate.await()
                    "session.status" -> statusResponse(running = true)
                    else -> okResponse()
                }
            },
            responseError = { "err" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.onAskRequested(askEvent("q1"))
        coordinator.respondAsk(emptyList(), cancelled = true)
        runCurrent()
        advanceTimeBy(15_001)
        runCurrent()

        assertNull(state.value.ask)
        assertTrue(state.value.pendingAsks.isEmpty())
        assertNull(state.value.error)
    }

    @Test
    fun pendingGatesRestoreDedupesByRequestIdAndKeepsHead() = runTest {
        val state = MutableStateFlow(AgentChatUiState(sessionId = "s1"))
        val coordinator = approvalCoordinator(state, mutableListOf())
        coordinator.onApprovalRequested(approvalEvent("a1"))
        coordinator.onAskRequested(askEvent("q1"))
        val originalHead = state.value.approval
        val originalAsk = state.value.ask
        val status = SessionStatusResult(
            running = true,
            active = true,
            matched = true,
            pendingGates = listOf(
                pendingApprovalGate("a1"),
                pendingApprovalGate("a3"),
                pendingApprovalGate("a3"),
                pendingAskGate("q1"),
                pendingAskGate("q3"),
                pendingAskGate("q3"),
            ),
        )

        coordinator.reconcileFromStatus("s1", status) {}
        assertEquals(listOf("a1", "a3"), state.value.pendingApprovals.map { it.requestId })
        assertEquals("a1", state.value.approval?.requestId)
        assertEquals(listOf("q1", "q3"), state.value.pendingAsks.map { it.requestId })
        assertEquals("q1", state.value.ask?.requestId)
        // Existing heads are never replaced by a probe-restored copy.
        assertSame(originalHead, state.value.approval)
        assertSame(originalAsk, state.value.ask)
        val restoredApproval = state.value.pendingApprovals.last()
        assertEquals("c-a3", restoredApproval.callId)
        assertEquals(listOf("bash"), restoredApproval.alwaysPatterns)
        assertEquals("abcdef12", restoredApproval.origin)
        assertEquals(ApprovalTier.ActionRequired, restoredApproval.tier)

        // A second identical probe restores nothing (dedup by request_id).
        coordinator.reconcileFromStatus("s1", status) {}
        assertEquals(listOf("a1", "a3"), state.value.pendingApprovals.map { it.requestId })
        assertEquals(listOf("q1", "q3"), state.value.pendingAsks.map { it.requestId })
    }

    @Test
    fun reconcileFromStatusResyncsOnNotRunningAndKeepsLiveStreamWhenGatesEmpty() = runTest {
        val state = MutableStateFlow(AgentChatUiState(sessionId = "s1"))
        val coordinator = approvalCoordinator(state, mutableListOf())
        var resyncs = 0

        // running == true && pending_gates empty: live turn, never reset.
        coordinator.reconcileFromStatus(
            "s1",
            SessionStatusResult(running = true, active = true, matched = true),
        ) { resyncs++ }
        assertEquals(0, resyncs)
        assertTrue(state.value.pendingApprovals.isEmpty())

        // running == false: turn ended while disconnected -> snapshot resync.
        coordinator.reconcileFromStatus(
            "s1",
            SessionStatusResult(running = false, active = true, matched = true),
        ) { resyncs++ }
        assertEquals(1, resyncs)

        // Unknown/mismatched status is a no-op.
        coordinator.reconcileFromStatus(
            "s1",
            SessionStatusResult(running = false, active = true, matched = false),
        ) { resyncs++ }
        coordinator.reconcileFromStatus(
            "s1",
            SessionStatusResult(running = false, active = false, matched = true),
        ) { resyncs++ }
        assertEquals(1, resyncs)
    }

    @Test
    fun pendingGateProbeDecisionMatrix() {
        assertEquals(PendingGateProbeDecision.IGNORE, pendingGateProbeDecision(null))
        assertEquals(
            PendingGateProbeDecision.IGNORE,
            pendingGateProbeDecision(SessionStatusResult(running = false, active = false, matched = true)),
        )
        assertEquals(
            PendingGateProbeDecision.IGNORE,
            pendingGateProbeDecision(SessionStatusResult(running = true, active = true, matched = false)),
        )
        assertEquals(
            PendingGateProbeDecision.RESYNC,
            pendingGateProbeDecision(SessionStatusResult(running = false, active = true, matched = true)),
        )
        assertEquals(
            PendingGateProbeDecision.RESTORE_GATES,
            pendingGateProbeDecision(
                SessionStatusResult(
                    running = true,
                    active = true,
                    matched = true,
                    pendingGates = listOf(pendingApprovalGate("a1")),
                ),
            ),
        )
        assertEquals(
            PendingGateProbeDecision.KEEP_LIVE_TURN,
            pendingGateProbeDecision(SessionStatusResult(running = true, active = true, matched = true)),
        )
    }

    @Test
    fun foregroundRecoveryRestoresGateStillHeldByEngine() = runTest {
        // ATT-33: backgrounding clears local gates; on foreground the
        // coordinator probes session.status and restores the gate.
        val state = MutableStateFlow(AgentChatUiState(sessionId = "s1"))
        var resynced = false
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { method, _ ->
                if (method == "session.status") {
                    statusResponse(
                        running = true,
                        pendingGates = listOf(
                            PendingGateView(
                                requestId = "a1",
                                kind = "approval",
                                approval = ApprovalPrompt(
                                    sessionId = "s1",
                                    callId = "c-a1",
                                    tool = "bash",
                                    summary = "run a1",
                                    arguments = JsonObject(emptyMap()),
                                    alwaysPatterns = emptyList(),
                                    tier = ApprovalTier.Routine,
                                ),
                            ),
                        ),
                    )
                } else {
                    okResponse()
                }
            },
            responseError = { "err" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.recoverGatesOnForeground { resynced = true }
        assertFalse(resynced)
        assertEquals("a1", state.value.approval?.requestId)
        assertEquals(listOf("a1"), state.value.pendingApprovals.map { it.requestId })
    }

    @Test
    fun pendingGateProbeDecisionForegroundResyncRules() {
        val idle = SessionStatusResult(running = false, active = true, matched = true)
        // Turn was running at background and finished there: resync,
        // even if the local-idle proof would otherwise claim synced.
        assertEquals(
            PendingGateProbeDecision.RESYNC,
            pendingGateProbeDecision(idle, wasRunningAtBackground = true, localIdleSynced = true),
        )
        // Proven idle+synced is the only idle skip.
        assertEquals(
            PendingGateProbeDecision.SKIP_IDLE_SYNCED,
            pendingGateProbeDecision(idle, wasRunningAtBackground = false, localIdleSynced = true),
        )
        // Idle without the synced proof still resyncs.
        assertEquals(
            PendingGateProbeDecision.RESYNC,
            pendingGateProbeDecision(idle, wasRunningAtBackground = false, localIdleSynced = false),
        )
        // Legacy one-arg mapping is unchanged (idle always resyncs).
        assertEquals(PendingGateProbeDecision.RESYNC, pendingGateProbeDecision(idle))
        // Live engine turn still restores gates / keeps the stream.
        val liveWithGate = SessionStatusResult(
            running = true,
            active = true,
            matched = true,
            pendingGates = listOf(pendingApprovalGate("a1")),
        )
        assertEquals(
            PendingGateProbeDecision.RESTORE_GATES,
            pendingGateProbeDecision(liveWithGate, wasRunningAtBackground = true, localIdleSynced = true),
        )
    }

    @Test
    fun foregroundRecoveryResyncsTurnFinishedInBackgroundAndSkipsIdleSynced() = runTest {
        fun coordinatorFor(state: MutableStateFlow<AgentChatUiState>) = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { method, _ ->
                if (method == "session.status") statusResponse(running = false) else okResponse()
            },
            responseError = { "err" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )

        // Local stream still reads running (background poll never
        // drained the finish): recovery must resync.
        val runningState = MutableStateFlow(AgentChatUiState(sessionId = "s1", running = true))
        var resyncedRunning = false
        coordinatorFor(runningState).recoverGatesOnForeground(
            wasRunningAtBackground = true,
            localSynced = true,
        ) { resyncedRunning = true }
        assertTrue(resyncedRunning)

        // Proven idle + synced: skip the resync.
        val idleState = MutableStateFlow(AgentChatUiState(sessionId = "s1"))
        var resyncedIdle = false
        coordinatorFor(idleState).recoverGatesOnForeground(
            wasRunningAtBackground = false,
            localSynced = true,
        ) { resyncedIdle = true }
        assertFalse(resyncedIdle)
    }
}
