package dev.aragent.agent

import dev.aragent.core.chatui.ChatAttachment
import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatTimelineItem
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

/** ATT-44 Batch 4 pure-helper contracts: hook warnings from
 *  `session.status`, live attachment merging, send-failure restore,
 *  drop orphan cleanup, and timeout-reconcile queue transitions. */
class Att44Batch4Test {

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

    @Test
    fun hookWarningsParseCodeAndMessageSkippingBlankAndNonObject() {
        val parsed = hookWarningsFromStatus(
            status(
                hookWarnings = listOf(
                    buildJsonObject {
                        put("code", "hooks_untrusted")
                        put("message", "project hooks are untrusted")
                    },
                    JsonPrimitive("junk"),
                    buildJsonObject {
                        put("code", "")
                        put("message", "")
                    },
                    buildJsonObject { put("message", "message only") },
                ),
            ),
        )
        assertEquals(
            listOf(
                HookWarningUi("hooks_untrusted", "project hooks are untrusted"),
                HookWarningUi("", "message only"),
            ),
            parsed,
        )
    }

    @Test
    fun withHookWarningsRequiresActiveMatchedAndClearsOnEmptyStatus() {
        val state = AgentChatUiState(sessionId = "s1")
        val warning = buildJsonObject {
            put("code", "hooks_broken")
            put("message", "hook file is broken")
        }
        // Inconclusive shapes (no active / mismatched actor) apply nothing.
        assertSame(state, withHookWarningsFromStatus(state, status(listOf(warning), active = false)))
        assertSame(state, withHookWarningsFromStatus(state, status(listOf(warning), matched = false)))

        val applied = withHookWarningsFromStatus(state, status(listOf(warning), pending = true))
        assertEquals(listOf(HookWarningUi("hooks_broken", "hook file is broken")), applied.hookWarnings)
        assertTrue(applied.hookPendingNextSession)

        // A later answered status with no warnings/pending clears both.
        val cleared = withHookWarningsFromStatus(applied, status())
        assertTrue(cleared.hookWarnings.isEmpty())
        assertTrue(!cleared.hookPendingNextSession)
    }

    @Test
    fun mergedAttachmentsFillStagedLocalFromJournaledData() {
        val existing = listOf(
            ChatAttachment(
                kind = "image",
                mime = "image/png",
                name = "a.png",
                dataBase64 = "",
                stagedPath = "att-1.bin",
            ),
        )
        val live = listOf(
            Attachment(
                kind = "image",
                mime = "image/png",
                name = "a.png",
                dataBase64 = "QUJD",
                stagedPath = "att-1.bin",
            ),
        )
        val merged = mergedUserMessageAttachments(existing, live)
        assertEquals(1, merged.size)
        assertEquals("QUJD", merged.single().dataBase64)
        assertEquals("att-1.bin", merged.single().stagedPath)
    }

    @Test
    fun mergedAttachmentsFillEmptyLiveFromLocalAndKeepStagedOnlyLive() {
        val existing = listOf(
            ChatAttachment("file", "text/plain", "n.txt", dataBase64 = "QUJD"),
        )
        val liveEmpty = listOf(
            Attachment(kind = "file", mime = "text/plain", name = "n.txt", dataBase64 = ""),
        )
        assertEquals("QUJD", mergedUserMessageAttachments(existing, liveEmpty).single().dataBase64)

        // Staged-only live entries (empty data + stagedPath) must not
        // be dropped the way the snapshot mapper drops them.
        val stagedOnly = mergedUserMessageAttachments(
            existing = emptyList(),
            live = listOf(
                Attachment(
                    kind = "image",
                    mime = "image/png",
                    name = "big.png",
                    dataBase64 = "",
                    stagedPath = "att-9.bin",
                ),
            ),
        )
        assertEquals(1, stagedOnly.size)
        assertEquals("att-9.bin", stagedOnly.single().stagedPath)

        // Elided journal payloads fill from the local copy when present.
        val elided = mergedUserMessageAttachments(
            existing,
            listOf(
                Attachment(
                    kind = "file",
                    mime = "text/plain",
                    name = "n.txt",
                    dataBase64 = ELIDED_ATTACHMENT_DATA,
                ),
            ),
        )
        assertEquals("QUJD", elided.single().dataBase64)
    }

    private fun staged(name: String) = UiAttachment(
        kind = "image",
        mime = "image/png",
        name = name,
        dataBase64 = "",
        stagedPath = "att-$name.bin",
    )

    @Test
    fun orphanedStagedAfterDropCoversNoRestoreAndCapTrim() {
        val chip = listOf(staged("a"), staged("b"))
        val pending = listOf(staged("c"))
        // No-restore drop: every chip file orphans, kept pending stays.
        val noRestore = orphanedStagedAttachmentsAfterDrop(
            chipAttachments = chip,
            pendingBefore = pending,
            keptPending = pending,
            restoreToDraft = false,
        )
        assertEquals(listOf("att-a.bin", "att-b.bin"), noRestore.map { it.stagedPath })

        // Restore over the cap (default limit 4): only the trimmed tail orphans.
        val chipFull = listOf(staged("a"), staged("b"), staged("c"))
        val pendingFull = listOf(staged("d"), staged("e"))
        val kept = (chipFull + pendingFull).take(4)
        val trimmed = orphanedStagedAttachmentsAfterDrop(
            chipAttachments = chipFull,
            pendingBefore = pendingFull,
            keptPending = kept,
            restoreToDraft = true,
        )
        assertEquals(listOf("att-e.bin"), trimmed.map { it.stagedPath })
    }

    @Test
    fun sendFailureRestoreIsSessionGuardedAndQueuedSendKeepsRunning() {
        val optimistic = ChatTimelineItem.Message(
            ChatMessage(id = "user-p1", role = "user", text = "hi"),
        )
        val other = ChatTimelineItem.Message(
            ChatMessage(id = "m2", role = "assistant", text = "keep"),
        )
        val state = AgentChatUiState(
            sessionId = "s1",
            input = "typed later",
            running = true,
            phase = UiPhase.Thinking,
            sessionStats = UiSessionStats(userMessages = 3),
            timeline = listOf(optimistic, other),
        )
        // Session switched while the RPC was in flight: untouched.
        assertSame(
            state,
            stateAfterSendFailure(state, "s2", queuedWhileRunning = false, "hi", emptyList(), "user-p1", "boom"),
        )
        // Queued steer failure: running turn + stats untouched, draft restored on top.
        val queued = stateAfterSendFailure(
            state,
            "s1",
            queuedWhileRunning = true,
            text = "hi",
            attachments = emptyList(),
            optimisticId = "user-p1",
            errorText = "boom",
        )
        assertTrue(queued.running)
        assertEquals("hi\n\ntyped later", queued.input)
        assertEquals(3L, queued.sessionStats?.userMessages)
        assertEquals(2, queued.timeline.size)
        // Fresh send failure: optimistic bubble drops, stats roll back.
        val fresh = stateAfterSendFailure(
            state,
            "s1",
            queuedWhileRunning = false,
            text = "hi",
            attachments = emptyList(),
            optimisticId = "user-p1",
            errorText = "boom",
        )
        assertTrue(!fresh.running)
        assertEquals(UiPhase.Ready, fresh.phase)
        assertEquals(listOf(other), fresh.timeline)
        assertEquals(2L, fresh.sessionStats?.userMessages)
        assertEquals("boom", fresh.error)
    }

    @Test
    fun timeoutReconcileHelpersAdvanceHeadAndSpareNonHead() {
        val approvals = listOf(
            UiApproval(requestId = "a1", tool = "bash", summary = "s1"),
            UiApproval(requestId = "a2", tool = "bash", summary = "s2"),
        )
        val state = AgentChatUiState(
            sessionId = "s1",
            approval = approvals.first(),
            pendingApprovals = approvals,
            approvalSubmitting = true,
            error = "timeoutError",
        )
        val headGone = approvalStateAfterTimeoutReconcile(state, "a1", "timeoutError")
        assertEquals(listOf("a2"), headGone.pendingApprovals.map { it.requestId })
        assertEquals("a2", headGone.approval?.requestId)
        assertTrue(!headGone.approvalSubmitting)
        assertEquals(null, headGone.error)

        val queuedGone = approvalStateAfterTimeoutReconcile(state, "a2", "timeoutError")
        assertEquals("a1", queuedGone.approval?.requestId)
        assertTrue(queuedGone.approvalSubmitting)
        assertEquals("timeoutError", queuedGone.error)

        val asks = listOf(UiAsk(requestId = "q1"), UiAsk(requestId = "q2"))
        val askState = AgentChatUiState(
            sessionId = "s1",
            ask = asks.first(),
            pendingAsks = asks,
            askSubmitting = true,
            error = "timeoutError",
        )
        val askGone = askStateAfterTimeoutReconcile(askState, "q1", "timeoutError")
        assertEquals(listOf("q2"), askGone.pendingAsks.map { it.requestId })
        assertEquals("q2", askGone.ask?.requestId)
        assertEquals(null, askGone.error)
    }
}
