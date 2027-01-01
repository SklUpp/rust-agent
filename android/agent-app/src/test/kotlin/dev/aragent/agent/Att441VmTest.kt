package dev.aragent.agent

import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

/** ATT-44.1 VM seams: hook-warning sync on session open, hook-action
 *  failure surface, staged-file deletion after a session switch, the
 *  foreground gate for overflow resyncs, and the confirmHookTrust
 *  banner states. The ViewModel itself cannot be instantiated in
 *  plain unit tests (android.jar stubs), so each test pins the pure
 *  helper the VM calls at that decision point. */
class Att441VmTest {

    private fun status(
        hookWarnings: List<kotlinx.serialization.json.JsonElement> = emptyList(),
        pending: Boolean? = null,
        active: Boolean = true,
        matched: Boolean = true,
    ) = SessionStatusResult(
        running = false,
        active = active,
        matched = matched,
        hookWarnings = hookWarnings,
        hookPendingNextSession = pending,
    )

    private fun staged(name: String) = UiAttachment(
        kind = "image",
        mime = "image/png",
        name = "$name.png",
        dataBase64 = "",
        stagedPath = "att-$name.bin",
    )

    // 1.1: the post-open status probe fills the banner immediately.

    @Test
    fun openProbeFillsUntrustedHookWarnings() {
        // State right after a successful open: surface freshly cleared.
        val opened = AgentChatUiState(sessionId = "s1", connected = true)
        val untrusted = buildJsonObject {
            put("code", "hooks_untrusted")
            put("message", "project hooks are untrusted")
        }
        val probed = stateAfterSessionStatusProbe(
            opened,
            "s1",
            status(listOf(untrusted), pending = true),
        )
        assertEquals(
            listOf(HookWarningUi("hooks_untrusted", "project hooks are untrusted")),
            probed.hookWarnings,
        )
        assertTrue(probed.hookPendingNextSession)
    }

    @Test
    fun openProbeIgnoresMismatchNullAndInactiveStatus() {
        val opened = AgentChatUiState(sessionId = "s1", connected = true)
        val warning = HookWarningUi("hooks_untrusted", "project hooks are untrusted")
        val withBanner = opened.copy(hookWarnings = listOf(warning), hookPendingNextSession = true)
        val untrusted = buildJsonObject {
            put("code", "hooks_untrusted")
            put("message", "project hooks are untrusted")
        }
        // Probe answered for a switched-away session: applies nothing.
        assertSame(
            withBanner,
            stateAfterSessionStatusProbe(withBanner, "s2", status(listOf(untrusted))),
        )
        // Timed-out/failed probe (null result): applies nothing.
        assertSame(withBanner, stateAfterSessionStatusProbe(withBanner, "s1", null))
        // Inconclusive status (no active actor): applies nothing.
        assertSame(
            withBanner,
            stateAfterSessionStatusProbe(withBanner, "s1", status(active = false)),
        )
        // Answered, active, empty: clears the surface.
        val cleared = stateAfterSessionStatusProbe(withBanner, "s1", status())
        assertTrue(cleared.hookWarnings.isEmpty())
        assertFalse(cleared.hookPendingNextSession)
    }

    @Test
    fun hookActionFailureSetsErrorAndKeepsBanner() {
        val warning = HookWarningUi("hooks_untrusted", "project hooks are untrusted")
        val state = AgentChatUiState(
            sessionId = "s1",
            connected = true,
            hookWarnings = listOf(warning),
            hookPendingNextSession = true,
        )
        val failed = hookActionErrorState(state, "s1", "trust failed")
        assertEquals("trust failed", failed.error)
        assertEquals(listOf(warning), failed.hookWarnings)
        assertTrue(failed.hookPendingNextSession)

        // Stale completion for a switched-away session sets nothing.
        assertSame(state, hookActionErrorState(state, "s2", "trust failed"))
        assertNull(state.error)
    }

    // 2.1: staged deletion never touches the other session's pending list.

    @Test
    fun sendFailureAfterSessionSwitchDeletesOnlyFailedSendAttachments() {
        val failedSend = staged("failed")
        val newSessionPending = staged("new-pending")
        val oldDraftPending = staged("old-draft")
        // Session switched while turn.prompt was in flight: the failed
        // send's file orphans, but pendingBefore (captured from the new
        // session's composer) is never reported for deletion — even
        // when its path is not in the kept list passed by the caller.
        val afterSwitch = stagedAttachmentsAfterSendFailure(
            attachments = listOf(failedSend),
            pendingBefore = listOf(oldDraftPending, newSessionPending),
            keptPending = listOf(newSessionPending),
            sessionMatched = false,
        )
        assertEquals(listOf(failedSend), afterSwitch)

        // Same session: cap-overflow candidates from both lists delete,
        // paths still kept in the composer survive.
        val sameSession = stagedAttachmentsAfterSendFailure(
            attachments = listOf(failedSend),
            pendingBefore = listOf(oldDraftPending, newSessionPending),
            keptPending = listOf(failedSend, newSessionPending),
            sessionMatched = true,
        )
        assertEquals(listOf(oldDraftPending), sameSession)
    }

    @Test
    fun cancelReconcileAfterSessionSwitchDeletesNothing() {
        val vanishedAtt = staged("a")
        val keptAtt = staged("b")
        val pending = listOf(staged("c"), staged("d"))
        val before = AgentChatUiState(
            sessionId = "s1",
            queuedPrompts = listOf(
                UiQueuedPrompt("p1", "one", attachments = listOf(vanishedAtt)),
                UiQueuedPrompt("p2", "two", attachments = listOf(keptAtt)),
            ),
            pendingAttachments = pending,
        )
        val serverQueue = listOf(UiQueuedPrompt("p2", "two", attachments = listOf(keptAtt)))
        val known = setOf("p1", "p2")
        val previousLimit = AttachmentLimitState.maxAttachments
        AttachmentLimitState.maxAttachments = 2
        try {
            // Matched session: vanished chip file + pending overflow
            // past the cap (cap 2 over [a, c, d]) -> [d] orphans.
            val matched = stagedAttachmentsAfterCancelReconcile(
                beforeState = before,
                updatedSessionId = "s1",
                sessionId = "s1",
                serverQueue = serverQueue,
                knownPromptIds = known,
            )
            assertEquals(listOf("att-d.bin"), matched.map { it.stagedPath })

            // Switched away before the reconcile landed: nothing
            // deletes, even though old session has orphan candidates.
            val switched = stagedAttachmentsAfterCancelReconcile(
                beforeState = before,
                updatedSessionId = "s2",
                sessionId = "s1",
                serverQueue = serverQueue,
                knownPromptIds = known,
            )
            assertTrue(switched.isEmpty())

            // Stale beforeState from another session also deletes nothing.
            val staleBefore = stagedAttachmentsAfterCancelReconcile(
                beforeState = before.copy(sessionId = "s2"),
                updatedSessionId = "s1",
                sessionId = "s1",
                serverQueue = serverQueue,
                knownPromptIds = known,
            )
            assertTrue(staleBefore.isEmpty())
        } finally {
            AttachmentLimitState.maxAttachments = previousLimit
        }
    }

    // 3.1: foreground gate.

    private fun eligibleState() = AgentChatUiState(sessionId = "s1", connected = true)

    @Test
    fun overflowResyncBlockedInBackgroundEvenWhenOtherwiseEligible() {
        val state = eligibleState()
        assertFalse(overflowResyncEligible(state, foreground = false, inFlightTurnRpcs = 0, sessionId = "s1"))
        assertTrue(overflowResyncEligible(state, foreground = true, inFlightTurnRpcs = 0, sessionId = "s1"))
    }

    @Test
    fun overflowResyncFencesBeyondForeground() {
        val state = eligibleState()
        fun eligible(s: AgentChatUiState, rpcs: Int = 0, sid: String? = "s1") =
            overflowResyncEligible(s, foreground = true, inFlightTurnRpcs = rpcs, sessionId = sid)
        assertFalse(eligible(state.copy(running = true)))
        assertFalse(eligible(state.copy(sessionBusy = true)))
        assertFalse(eligible(state.copy(connected = false)))
        assertFalse(eligible(state, rpcs = 1))
        assertFalse(eligible(state, sid = "s2"))
        assertFalse(eligible(state, sid = null))
        assertFalse(eligible(state.copy(approval = UiApproval("r1", "tool", "summary"))))
        assertFalse(
            eligible(state.copy(pendingApprovals = listOf(UiApproval("r1", "tool", "summary")))),
        )
        assertFalse(eligible(state.copy(ask = UiAsk("r1"))))
        assertFalse(eligible(state.copy(pendingAsks = listOf(UiAsk("r1")))))
    }

    // 3.3: confirmHookTrust banner states.

    @Test
    fun hookTrustBannerStaysWhileRunningOrBusy() {
        val warning = HookWarningUi("hooks_untrusted", "project hooks are untrusted")
        val running = AgentChatUiState(
            sessionId = "s1",
            connected = true,
            running = true,
            hookWarnings = listOf(warning),
        )
        assertFalse(hookTrustReopenEligible(running, inFlightTurnRpcs = 0))
        assertFalse(
            hookTrustReopenEligible(running.copy(running = false, sessionBusy = true), 0),
        )
        assertFalse(
            hookTrustReopenEligible(running.copy(running = false), inFlightTurnRpcs = 1),
        )
        // Idle + no turn RPC in flight: the reopen may proceed.
        assertTrue(hookTrustReopenEligible(running.copy(running = false), inFlightTurnRpcs = 0))
    }

    @Test
    fun hookTrustBannerRemainsAfterFailedReopenAndClearsAfterSuccess() {
        val warning = HookWarningUi("hooks_untrusted", "project hooks are untrusted")
        val base = AgentChatUiState(
            sessionId = "s1",
            connected = true,
            hookWarnings = listOf(warning),
        )
        // Idle + reopen error (state.error set by openSessionInternal):
        // banner remains.
        assertFalse(hookTrustReopenClearedBanner(base.copy(error = "session not found"), "s1"))
        // Idle + successful reopen: banner clears.
        assertTrue(hookTrustReopenClearedBanner(base.copy(error = null), "s1"))
        // Reopen landed on a different session: never clears this banner.
        assertFalse(hookTrustReopenClearedBanner(base.copy(sessionId = "s2"), "s1"))
        // The error case also matches the RPC-failure surface: error is
        // set while warnings stay — the same state the banner guard reads.
        val failed = hookActionErrorState(base, "s1", "boom")
        assertFalse(hookTrustReopenClearedBanner(failed, "s1"))
        assertEquals(listOf(warning), failed.hookWarnings)
    }
}
