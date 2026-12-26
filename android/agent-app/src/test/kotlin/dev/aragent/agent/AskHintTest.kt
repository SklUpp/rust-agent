package dev.aragent.agent

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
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
            Json.parseToJsonElement(
                """{"request_id":"r1","call_id":"c","questions":[{"id":"q1","question":"Q?","hint":"Pick one","options":[{"label":"x"}]}]}""",
            ).jsonObject,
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
            Json.parseToJsonElement(
                """{"request_id":"r1","call_id":"c","questions":[{"id":"q1","question":"Q?","options":[{"label":"x"}]}]}""",
            ).jsonObject,
        )
        assertEquals("", state.value.ask?.questions?.single()?.hint)
    }
}
