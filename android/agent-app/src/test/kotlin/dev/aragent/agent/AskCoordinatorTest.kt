package dev.aragent.agent

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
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

    private fun approvalEvent(
        requestId: String,
        alwaysPatterns: List<String> = emptyList(),
    ): AgentEvent.ApprovalRequested =
        AgentEvent.ApprovalRequested(
            requestId = requestId,
            sessionId = "s1",
            callId = "c-$requestId",
            tool = "bash",
            summary = "run $requestId",
            alwaysPatterns = alwaysPatterns,
            tier = ApprovalTier.Routine,
        )

    private fun okResponse() = JsonObject(mapOf("ok" to JsonPrimitive(true)))

    private fun TestScope.approvalCoordinator(
        state: MutableStateFlow<AgentChatUiState>,
        sent: MutableList<JsonObject>,
    ) = AskCoordinator(
        state = state,
        scope = backgroundScope,
        sendRequest = { _, params ->
            sent += params
            okResponse()
        },
        responseError = { "err" },
        responseErrorCode = { null },
        toolArgs = { "" },
    )

    @Test
    fun onApprovalRequestedMapsTierOriginAndPatterns() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val coordinator = approvalCoordinator(state, mutableListOf())
        coordinator.onApprovalRequested(
            AgentEvent.ApprovalRequested(
                requestId = "r9",
                sessionId = "s-sub-abcdef123456",
                callId = "c9",
                tool = "bash",
                summary = "run",
                alwaysPatterns = listOf("bash"),
                origin = "abcdef12",
                tier = ApprovalTier.ActionRequired,
            ),
        )
        val shown = state.value.pendingApprovals.single()
        assertEquals(listOf("bash"), shown.alwaysPatterns)
        assertEquals("abcdef12", shown.origin)
        assertEquals(ApprovalTier.ActionRequired, shown.tier)
    }

    @Test
    fun explicitDenyRespondsHeadOnlyAndNothingIsSentBeforeExplicitRespond() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val sent = mutableListOf<JsonObject>()
        val coordinator = approvalCoordinator(state, sent)
        coordinator.onApprovalRequested(approvalEvent("a1"))
        coordinator.onApprovalRequested(approvalEvent("a2"))
        // (X)/swipe collapse is presentation-only: no approval.respond
        // (especially not DENY) is sent until an explicit respond.
        assertTrue(sent.isEmpty())
        assertEquals("a1", state.value.approval?.requestId)
        coordinator.respondApproval(ApprovalChoice.DENY)
        runCurrent()
        assertEquals(1, sent.size)
        assertEquals(JsonPrimitive("a1"), sent[0]["request_id"])
        assertEquals(JsonPrimitive(false), sent[0]["allow"])
        assertEquals(listOf("a2"), state.value.pendingApprovals.map { it.requestId })
        assertEquals("a2", state.value.approval?.requestId)
    }

    @Test
    fun stopApprovalsDeniesWholeQueue() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val sent = mutableListOf<JsonObject>()
        val coordinator = approvalCoordinator(state, sent)
        coordinator.onApprovalRequested(approvalEvent("a1"))
        coordinator.onApprovalRequested(approvalEvent("a2"))
        coordinator.stopApprovals()
        runCurrent()
        assertEquals(
            listOf("a1", "a2"),
            sent.map { (it["request_id"] as? JsonPrimitive)?.content },
        )
        assertTrue(state.value.pendingApprovals.isEmpty())
        assertNull(state.value.approval)
    }

    @Test
    fun stopApprovalsDrainsSubmittingEvenWhenNewApprovalArrives() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val gate = CompletableDeferred<JsonObject>()
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { _, _ -> gate.await() },
            responseError = { "err" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.onApprovalRequested(approvalEvent("a1"))
        coordinator.onApprovalRequested(approvalEvent("a2"))
        coordinator.stopApprovals()
        runCurrent()
        // A fresh approval lands behind the stopping queue.
        coordinator.onApprovalRequested(approvalEvent("a3"))
        gate.complete(okResponse())
        runCurrent()
        assertEquals(listOf("a3"), state.value.pendingApprovals.map { it.requestId })
        assertEquals("a3", state.value.approval?.requestId)
        assertFalse(state.value.approvalSubmitting)
    }

    @Test
    fun allowAlwaysSendsRememberedPatterns() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val sent = mutableListOf<JsonObject>()
        val coordinator = approvalCoordinator(state, sent)
        coordinator.onApprovalRequested(approvalEvent("a1", alwaysPatterns = listOf("bash:ls")))
        coordinator.respondApproval(ApprovalChoice.ALLOW_ALWAYS)
        runCurrent()
        assertEquals(JsonPrimitive(true), sent.single()["allow"])
        assertEquals(
            JsonPrimitive("bash:ls"),
            (sent.single()["always_patterns"] as? kotlinx.serialization.json.JsonArray)?.single(),
        )
    }

    private fun askEvent(requestId: String): AgentEvent.AskRequested =
        AgentEvent.AskRequested(
            requestId = requestId,
            sessionId = "s1",
            callId = "c",
            questions = listOf(
                AskQuestion(
                    id = "q1",
                    question = "Q?",
                    options = listOf(AskOption(label = "x")),
                ),
            ),
        )

    private fun errorResponse() = JsonObject(mapOf("ok" to JsonPrimitive(false), "error" to JsonPrimitive("boom")))

    @Test
    fun concurrentAsksQueueFifoWithoutOverwritingActive() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val sent = mutableListOf<JsonObject>()
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { _, params ->
                sent += params
                okResponse()
            },
            responseError = { "boom" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.onAskRequested(askEvent("a"))
        coordinator.onAskRequested(askEvent("b"))
        assertEquals(listOf("a", "b"), state.value.pendingAsks.map { it.requestId })
        assertEquals("a", state.value.ask?.requestId)

        coordinator.respondAsk(listOf(UiAskAnswer(id = "q1", selectedOptions = listOf("x"))), cancelled = false)
        runCurrent()
        assertEquals("b", state.value.ask?.requestId)
        assertEquals(listOf("b"), state.value.pendingAsks.map { it.requestId })
        assertEquals("a", (sent.single()["request_id"] as? JsonPrimitive)?.content)

        coordinator.respondAsk(listOf(UiAskAnswer(id = "q1", selectedOptions = listOf("x"))), cancelled = false)
        runCurrent()
        assertNull(state.value.ask)
        assertTrue(state.value.pendingAsks.isEmpty())
        assertEquals(listOf("a", "b"), sent.map { (it["request_id"] as? JsonPrimitive)?.content })
    }

    @Test
    fun cancelAskWithoutCardCancelsOnlyItsOwnRequestIdAndKeepsActiveAsk() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val sent = mutableListOf<JsonObject>()
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { _, params ->
                sent += params
                okResponse()
            },
            responseError = { "boom" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.onAskRequested(askEvent("active"))
        state.update { it.copy(askSubmitting = true) }
        coordinator.onMalformedAskRequested("malformed")
        runCurrent()
        val cancel = sent.single()
        assertEquals("malformed", (cancel["request_id"] as? JsonPrimitive)?.content)
        assertEquals("true", cancel["cancelled"]?.toString())
        assertEquals("active", state.value.ask?.requestId)
        assertEquals(listOf("active"), state.value.pendingAsks.map { it.requestId })
        assertTrue(state.value.askSubmitting)
        assertNull(state.value.error)
    }

    @Test
    fun staleFailureDoesNotClobberNewerAsk() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val gate = CompletableDeferred<JsonObject>()
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { _, _ -> gate.await() },
            responseError = { "boom" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.onAskRequested(askEvent("a"))
        coordinator.respondAsk(listOf(UiAskAnswer(id = "q1", selectedOptions = listOf("x"))), cancelled = false)
        assertNull(state.value.ask)

        coordinator.onAskRequested(askEvent("b"))
        state.update { it.copy(askSubmitting = true) }
        gate.complete(errorResponse())
        runCurrent()

        assertEquals("b", state.value.ask?.requestId)
        assertTrue(state.value.askSubmitting)
        assertNull(state.value.error)
    }

    @Test
    fun failureAfterSessionChangeDoesNotRestore() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val gate = CompletableDeferred<JsonObject>()
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { _, _ -> gate.await() },
            responseError = { "boom" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.onAskRequested(askEvent("a"))
        coordinator.respondAsk(listOf(UiAskAnswer(id = "q1", selectedOptions = listOf("x"))), cancelled = false)
        state.update { it.copy(sessionId = "s2") }
        gate.complete(errorResponse())
        runCurrent()

        assertNull(state.value.ask)
        assertNull(state.value.error)
    }

    @Test
    fun failureRestoresAskWhenStillCurrent() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val gate = CompletableDeferred<JsonObject>()
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { _, _ -> gate.await() },
            responseError = { "boom" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.onAskRequested(askEvent("a"))
        coordinator.respondAsk(listOf(UiAskAnswer(id = "q1", selectedOptions = listOf("x"))), cancelled = false)
        gate.complete(errorResponse())
        runCurrent()

        assertEquals("a", state.value.ask?.requestId)
        assertEquals("boom", state.value.error)
    }

    @Test
    fun externalClearAfterOptimisticClearDoesNotRestore() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val gate = CompletableDeferred<JsonObject>()
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { _, _ -> gate.await() },
            responseError = { "boom" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.onAskRequested(askEvent("a"))
        coordinator.respondAsk(listOf(UiAskAnswer(id = "q1", selectedOptions = listOf("x"))), cancelled = false)
        // VM-side clear (session switch/disconnect/new turn) after the
        // optimistic clear already nulled the ask: invisible to any
        // state-transition collector, so the VM invalidates explicitly.
        coordinator.invalidateAsk()
        gate.complete(errorResponse())
        runCurrent()

        assertNull(state.value.ask)
        assertNull(state.value.error)
    }

    @Test
    fun malformedOutcomeSuppressedWhileValidAskPending() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val malformedGate = CompletableDeferred<JsonObject>()
        val answerGate = CompletableDeferred<JsonObject>()
        val gates = ArrayDeque(listOf(malformedGate, answerGate))
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { _, _ -> gates.removeFirst().await() },
            responseError = { "boom" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.onAskRequested(askEvent("b"))
        // Malformed ask event (no parsable questions) while B is pending:
        // auto-cancel is sent, but its outcome must never touch state.
        coordinator.onAskRequested(
            AgentEvent.AskRequested(
                requestId = "m1",
                sessionId = "s1",
                callId = "c",
                questions = emptyList(),
            ),
        )
        coordinator.respondAsk(listOf(UiAskAnswer(id = "q1", selectedOptions = listOf("x"))), cancelled = false)
        malformedGate.complete(errorResponse())
        answerGate.complete(JsonObject(mapOf("ok" to JsonPrimitive(true))))
        runCurrent()

        assertNull(state.value.ask)
        assertNull(state.value.error)
    }

    @Test
    fun malformedAskRequestSendsCancelledResponseWithoutCard() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val sent = mutableListOf<String>()
        val params = mutableListOf<JsonObject>()
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { method, body ->
                sent += method
                params += body
                JsonObject(mapOf("ok" to JsonPrimitive(true)))
            },
            responseError = { "boom" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.onMalformedAskRequested("m1")
        runCurrent()

        assertEquals(listOf("ask.respond"), sent)
        assertEquals("m1", params.single()["request_id"].toString().trim('"'))
        assertEquals("true", params.single()["cancelled"].toString())
        assertNull(state.value.ask)
        assertNull(state.value.error)

        coordinator.onMalformedAskRequested(" ")
        runCurrent()
        assertEquals(listOf("ask.respond"), sent)
    }

    @Test
    fun toolResultForInFlightAskSuppressesLateFailureRestore() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val gate = CompletableDeferred<JsonObject>()
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { _, _ -> gate.await() },
            responseError = { "boom" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.onAskRequested(askEvent("a"))
        coordinator.respondAsk(listOf(UiAskAnswer(id = "q1", selectedOptions = listOf("x"))), cancelled = false)
        assertNull(state.value.ask)
        // Engine finished the ask call while our response is in flight:
        // the late failure must not resurrect the answered prompt.
        coordinator.onToolResult("c")
        gate.complete(errorResponse())
        runCurrent()

        assertNull(state.value.ask)
        assertNull(state.value.error)
    }

    @Test
    fun toolResultForOtherCallKeepsRestoreOnFailure() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val gate = CompletableDeferred<JsonObject>()
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { _, _ -> gate.await() },
            responseError = { "boom" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.onAskRequested(askEvent("a"))
        coordinator.respondAsk(listOf(UiAskAnswer(id = "q1", selectedOptions = listOf("x"))), cancelled = false)
        coordinator.onToolResult("some-other-call")
        gate.complete(errorResponse())
        runCurrent()

        assertEquals("a", state.value.ask?.requestId)
        assertEquals("boom", state.value.error)
    }

    private fun askQuestion(multi: Boolean, options: List<UiAskOption> = listOf(UiAskOption("x"))) =
        UiAskQuestion(id = "q1", question = "Q?", options = options, multi = multi)

    @Test
    fun singleCustomSelectedEmptyBlocksAndTextAnswers() {
        val q = askQuestion(multi = false)
        assertFalse(isAskQuestionAnswered(q, listOf("x"), customSelected = true, customText = "  "))
        assertTrue(isAskQuestionAnswered(q, emptyList(), customSelected = true, customText = "mine"))
        assertTrue(isAskQuestionAnswered(q, listOf("x"), customSelected = false, customText = ""))
        assertFalse(isAskQuestionAnswered(q, emptyList(), customSelected = false, customText = ""))
    }

    @Test
    fun multiCustomEmptyBlocksEvenWithReadyPick() {
        val q = askQuestion(multi = true)
        assertFalse(isAskQuestionAnswered(q, listOf("x"), customSelected = true, customText = ""))
        assertTrue(isAskQuestionAnswered(q, listOf("x"), customSelected = true, customText = "mine"))
        assertTrue(isAskQuestionAnswered(q, listOf("x"), customSelected = false, customText = ""))
    }

    @Test
    fun freeTextQuestionNeedsNonBlankText() {
        val q = askQuestion(multi = false, options = emptyList())
        assertFalse(isAskQuestionAnswered(q, emptyList(), customSelected = false, customText = " "))
        assertTrue(isAskQuestionAnswered(q, emptyList(), customSelected = false, customText = "free"))
    }

    @Test
    fun buildAnswerEncodesCustomIntoCustomInputOnly() {
        val single = askQuestion(multi = false)
        assertEquals(
            UiAskAnswer(id = "q1", selectedOptions = emptyList(), customInput = "mine"),
            buildUiAskAnswer(single, listOf("x"), customSelected = true, customText = " mine "),
        )
        assertEquals(
            UiAskAnswer(id = "q1", selectedOptions = listOf("x")),
            buildUiAskAnswer(single, listOf("x"), customSelected = false, customText = "leftover"),
        )
        val multi = askQuestion(multi = true)
        assertEquals(
            UiAskAnswer(id = "q1", selectedOptions = listOf("x"), customInput = "mine"),
            buildUiAskAnswer(multi, listOf("x"), customSelected = true, customText = "mine"),
        )
        val free = askQuestion(multi = false, options = emptyList())
        assertEquals(
            UiAskAnswer(id = "q1", customInput = "free"),
            buildUiAskAnswer(free, emptyList(), customSelected = false, customText = " free "),
        )
    }
}
