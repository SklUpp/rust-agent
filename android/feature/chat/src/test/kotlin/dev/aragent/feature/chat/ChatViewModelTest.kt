package dev.aragent.feature.chat

import dev.aragent.core.data.rpc.AgentBackend
import dev.aragent.core.data.rpc.AgentRepository
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TestWatcher
import org.junit.runner.Description

@OptIn(ExperimentalCoroutinesApi::class)
class MainDispatcherRule(
    val dispatcher: TestDispatcher = StandardTestDispatcher(),
) : TestWatcher() {
    override fun starting(description: Description) {
        Dispatchers.setMain(dispatcher)
    }

    override fun finished(description: Description) {
        Dispatchers.resetMain()
    }
}

class ChatViewModelTest {

    @get:Rule
    val mainDispatcherRule = MainDispatcherRule()

    private class FakeBackend : AgentBackend {
        override val frames = MutableSharedFlow<String>(replay = 32, extraBufferCapacity = 32)
        var messagesResult = """{"messages":[]}"""
        var stateResult = """{"isStreaming":false}"""

        val sent = mutableListOf<String>()

        override fun sendCommand(commandJson: String): String {
            sent += commandJson
            return """{"ok":true}"""
        }
        override fun getState(): String = stateResult
        override fun getMessages(): String = messagesResult
        override fun setForegroundActive(active: Boolean) = Unit
        override fun cancelTurn(): String = """{"ok":true}"""
        override fun startRuntime(configJson: String): String = """{"ok":true}"""
        override fun routerStatus(): String = """{"status":"stopped"}"""
        override fun startRouter(configJson: String): String = """{"status":"running"}"""
        override fun stopRouter(): Int = 0
    }

    @Test
    fun rebindSnapshotLoadsMessages() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        backend.messagesResult =
            """{"messages":[{"role":"user","content":"hello from snapshot"}]}"""
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))

        advanceUntilIdle()

        val message = viewModel.state.value.messages.single()
        assertEquals("user", message.role)
        assertEquals("hello from snapshot", message.text)
    }

    @Test
    fun streamDeltasAccumulateIntoAssistantMessage() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        backend.frames.emit(
            """{"type":"message_update","message":{"role":"assistant","content":""},""" +
                """"assistantMessageEvent":{"type":"text_delta","delta":"Hel"}}""",
        )
        backend.frames.emit(
            """{"type":"message_update","message":{"role":"assistant","content":""},""" +
                """"assistantMessageEvent":{"type":"text_delta","delta":"lo"}}""",
        )
        advanceUntilIdle()

        val assistant = viewModel.state.value.messages.single()
        assertEquals("assistant", assistant.role)
        assertEquals("Hello", assistant.text)
        assertEquals(true, viewModel.state.value.streaming)
    }

    @Test
    fun nativeUserEchoReplacesLocalEcho() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.sendPrompt("hello")
        backend.frames.emit(
            """{"type":"message_start","message":{"id":"native-1","role":"user","content":"hello"}}""",
        )
        advanceUntilIdle()

        val userMessages = viewModel.state.value.messages.filter { it.role == "user" }
        assertEquals(1, userMessages.size)
        assertEquals("native-1", userMessages.single().id)
        assertEquals("hello", userMessages.single().text)
    }

    @Test
    fun availableModelsArePopulatedWithoutAutoSelection() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        backend.frames.emit(
            """{"type":"response","command":"get_available_models","success":true,"data":{"models":[""" +
                """{"provider":"router","id":"model-a"},""" +
                """{"provider":"openai","id":"gpt-5"}""" +
                """]}}""",
        )
        advanceUntilIdle()

        assertEquals(2, viewModel.state.value.availableModels.size)
        assertEquals("router/model-a", viewModel.state.value.availableModels[0].label)
        assertEquals("openai/gpt-5", viewModel.state.value.availableModels[1].label)
        assertEquals(false, backend.sent.any { it.contains("\"set_model\"") })
        assertEquals(false, viewModel.state.value.error != null)
    }

    @Test
    fun cancelRequestDismissesMatchingDialog() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        backend.frames.emit(
            """{"type":"extension_ui_request","id":"ui-cancel","method":"confirm","title":"Approve"}""",
        )
        advanceUntilIdle()
        assertEquals("ui-cancel", viewModel.state.value.dialog?.id)

        backend.frames.emit(
            """{"type":"extension_ui_request","id":"cancel-1","method":"cancel","targetId":"ui-cancel"}""",
        )
        advanceUntilIdle()

        assertEquals(null, viewModel.state.value.dialog)
    }

    @Test
    fun extensionUiRequestBecomesDialogState() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        backend.frames.emit(
            """{"type":"extension_ui_request","id":"ui-1","method":"confirm",""" +
                """"title":"Approve tool execution","message":"Run the tool?"}""",
        )
        advanceUntilIdle()

        val dialog = viewModel.state.value.dialog
        assertNotNull(dialog)
        assertEquals("ui-1", dialog?.id)
        assertEquals("confirm", dialog?.method)
    }

    @Test
    fun readyReloadsSnapshotWithoutOverwritingConfiguredModel() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        backend.stateResult = """{"isStreaming":false,"model":{"provider":"router","id":"custom"}}"""
        backend.messagesResult = """{"messages":[{"role":"assistant","content":"new workspace"}]}"""
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        backend.frames.emit("""{"type":"ready"}""")
        backend.frames.emit(
            """{"type":"response","command":"get_available_models","success":true,""" +
                """"data":{"models":[{"provider":"openai","id":"gpt-5"}]}}""",
        )
        advanceUntilIdle()

        assertEquals("new workspace", viewModel.state.value.messages.single().text)
        assertEquals(false, backend.sent.any { it.contains("\"set_model\"") })
    }

    @Test
    fun snapshotRebuildsChronologicalTimelineWithToolCallsAndResults() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        backend.messagesResult = """
            {"messages":[
                {"role":"user","content":"read Cargo.toml"},
                {"role":"assistant","content":[
                    {"type":"text","text":"Checking file."},
                    {"type":"toolCall","id":"call-1","name":"read","arguments":{"path":"Cargo.toml"}}
                ]},
                {"role":"toolResult","toolCallId":"call-1","toolName":"read","content":"[package]","isError":false},
                {"role":"assistant","content":[{"type":"text","text":"Done."}]}
            ]}
        """.trimIndent()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        val timeline = viewModel.state.value.timeline
        assertEquals(4, timeline.size)
        assertEquals(true, timeline[0] is ChatTimelineItem.Message)
        assertEquals(true, timeline[1] is ChatTimelineItem.Message)
        val tool = (timeline[2] as ChatTimelineItem.Tool).tool
        assertEquals("read", tool.name)
        assertEquals("Cargo.toml", tool.argsSummary)
        assertEquals("[package]", tool.output)
        assertEquals(false, tool.running)
        assertEquals("Done.", (timeline[3] as ChatTimelineItem.Message).message.text)
    }
}
