package dev.aragent.agent

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

internal fun approval(requestId: String, callId: String = ""): UiApproval =
    UiApproval(
        requestId = requestId,
        tool = "bash",
        summary = "run $requestId",
        callId = callId,
    )

internal fun approvalEvent(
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

internal fun okResponse() = JsonObject(mapOf("ok" to JsonPrimitive(true)))

@OptIn(ExperimentalCoroutinesApi::class)
internal fun TestScope.approvalCoordinator(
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

internal fun askEvent(requestId: String): AgentEvent.AskRequested =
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

internal fun errorResponse() = JsonObject(mapOf("ok" to JsonPrimitive(false), "error" to JsonPrimitive("boom")))

internal fun askQuestion(multi: Boolean, options: List<UiAskOption> = listOf(UiAskOption("x"))) =
    UiAskQuestion(id = "q1", question = "Q?", options = options, multi = multi)

internal fun statusResponse(
    running: Boolean,
    pendingGates: List<PendingGateView> = emptyList(),
    active: Boolean = true,
    matched: Boolean = true,
): JsonObject = JsonObject(
    mapOf(
        "ok" to JsonPrimitive(true),
        "result" to JsonObject(
            mapOf(
                "running" to JsonPrimitive(running),
                "active" to JsonPrimitive(active),
                "matched" to JsonPrimitive(matched),
                "pending_gates" to JsonArray(pendingGates.map { gateJson(it) }),
            ),
        ),
    ),
)

internal fun gateJson(gate: PendingGateView): JsonObject {
    val fields = mutableMapOf<String, JsonElement>(
        "request_id" to JsonPrimitive(gate.requestId),
        "kind" to JsonPrimitive(gate.kind),
    )
    gate.approval?.let { approval ->
        fields["approval"] = JsonObject(
            mapOf(
                "session_id" to JsonPrimitive(approval.sessionId),
                "call_id" to JsonPrimitive(approval.callId),
                "tool" to JsonPrimitive(approval.tool),
                "summary" to JsonPrimitive(approval.summary),
                "arguments" to approval.arguments,
                "always_patterns" to JsonArray(approval.alwaysPatterns.map { JsonPrimitive(it) }),
                "origin" to JsonPrimitive(approval.origin),
                "tier" to JsonPrimitive(
                    when (approval.tier) {
                        ApprovalTier.Routine -> "routine"
                        ApprovalTier.ActionRequired -> "action_required"
                    },
                ),
            ),
        )
    }
    gate.ask?.let { ask ->
        fields["ask"] = JsonObject(
            mapOf(
                "session_id" to JsonPrimitive(ask.sessionId),
                "call_id" to JsonPrimitive(ask.callId),
                "questions" to JsonArray(
                    ask.questions.map { question ->
                        JsonObject(
                            mapOf(
                                "id" to JsonPrimitive(question.id),
                                "question" to JsonPrimitive(question.question),
                                "options" to JsonArray(
                                    question.options.map { option ->
                                        JsonObject(mapOf("label" to JsonPrimitive(option.label)))
                                    },
                                ),
                            ),
                        )
                    },
                ),
            ),
        )
    }
    return JsonObject(fields)
}

internal fun pendingApprovalGate(requestId: String): PendingGateView =
    PendingGateView(
        requestId = requestId,
        kind = "approval",
        approval = ApprovalPrompt(
            sessionId = "s1",
            callId = "c-$requestId",
            tool = "bash",
            summary = "run $requestId",
            arguments = JsonObject(emptyMap()),
            alwaysPatterns = listOf("bash"),
            origin = "abcdef12",
            tier = ApprovalTier.ActionRequired,
        ),
    )

internal fun pendingAskGate(requestId: String): PendingGateView =
    PendingGateView(
        requestId = requestId,
        kind = "ask",
        ask = AskPrompt(
            sessionId = "s1",
            callId = "c-$requestId",
            questions = listOf(
                AskQuestion(id = "q1", question = "Q?", options = listOf(AskOption(label = "x"))),
            ),
        ),
    )
