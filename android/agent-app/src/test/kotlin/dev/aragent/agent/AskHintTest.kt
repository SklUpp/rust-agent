package dev.aragent.agent

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class AskHintTest {

    @Test
    fun hintIsParsedOntoQuestion() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { _, _ -> JsonObject(emptyMap()) },
            responseError = { "boom" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.onAskRequested(
            AgentEvent.AskRequested(
                requestId = "r1",
                sessionId = "s1",
                callId = "c",
                questions = listOf(
                    AskQuestion(
                        id = "q1",
                        question = "Q?",
                        hint = "Pick one",
                        options = listOf(AskOption(label = "x")),
                    ),
                ),
            ),
        )
        assertEquals("Pick one", state.value.ask?.questions?.single()?.hint)
    }

    @Test
    fun absentHintDefaultsToBlank() = runTest {
        val state = MutableStateFlow(AgentChatUiState())
        val coordinator = AskCoordinator(
            state = state,
            scope = backgroundScope,
            sendRequest = { _, _ -> JsonObject(emptyMap()) },
            responseError = { "boom" },
            responseErrorCode = { null },
            toolArgs = { "" },
        )
        coordinator.onAskRequested(
            AgentEvent.AskRequested(
                requestId = "r1",
                sessionId = "s1",
                callId = "c",
                questions = listOf(
                    AskQuestion(
                        id = "q1",
                        question = "Q?",
                        options = listOf(AskOption(label = "x")),
                    ),
                ),
            ),
        )
        assertEquals("", state.value.ask?.questions?.single()?.hint)
    }
}
