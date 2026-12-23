package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Test

class AskCoordinatorTest {
    private fun approval(requestId: String, callId: String = ""): UiApproval =
        UiApproval(
            requestId = requestId,
            tool = "bash",
            summary = "run $requestId",
            callId = callId,
        )

    @Test
    fun enqueuePreservesReceiptOrder() {
        val first = approval("a1")
        val second = approval("a2")
        val third = approval("a3")

        assertEquals(listOf(first, second, third), enqueueApproval(enqueueApproval(enqueueApproval(emptyList(), first), second), third))
    }

    @Test
    fun enqueueDeduplicatesByRequestId() {
        val queued = listOf(approval("a1"))

        assertEquals(queued, enqueueApproval(queued, approval("a1", callId = "other")))
    }

    @Test
    fun dequeueAdvancesHeadAndLeavesRestIntact() {
        val queue = listOf(approval("a1"), approval("a2"), approval("a3"))

        assertEquals(listOf(approval("a2"), approval("a3")), dequeueApproval(queue, "a1"))
        assertEquals(listOf(approval("a1"), approval("a3")), dequeueApproval(queue, "a2"))
    }

    @Test
    fun dequeueUnknownRequestIdIsNoOp() {
        val queue = listOf(approval("a1"), approval("a2"))

        assertEquals(queue, dequeueApproval(queue, "missing"))
        assertEquals(emptyList<UiApproval>(), dequeueApproval(emptyList(), "a1"))
    }

    @Test
    fun removeApprovalsForCallDropsOnlyMatchingCall() {
        val queue = listOf(approval("a1", callId = "c1"), approval("a2", callId = "c2"), approval("a3", callId = "c1"))

        assertEquals(listOf(approval("a2", callId = "c2")), removeApprovalsForCall(queue, "c1"))
    }

    @Test
    fun removeApprovalsForCallWithBlankCallIdIsNoOp() {
        val queue = listOf(approval("a1"), approval("a2", callId = "c2"))

        assertSame(queue, removeApprovalsForCall(queue, ""))
        assertSame(queue, removeApprovalsForCall(queue, "   "))
    }
}
