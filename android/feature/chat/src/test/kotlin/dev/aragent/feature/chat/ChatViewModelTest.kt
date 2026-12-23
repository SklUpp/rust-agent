package dev.aragent.feature.chat

import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.data.rpc.AgentBackend
import dev.aragent.core.data.rpc.AgentRepository
import dev.aragent.core.data.rpc.InspectorSection
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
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
        var messagesCalls = 0

        override fun sendCommand(commandJson: String): String {
            sent += commandJson
            return """{"ok":true}"""
        }
        override fun getState(): String = stateResult
        override fun getMessages(): String {
            messagesCalls += 1
            return messagesResult
        }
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
    fun availableModelsCarryUpstreamMetadataWhenSent() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        backend.frames.emit(
            """{"type":"response","command":"get_available_models","success":true,"data":{"models":[""" +
                """{"provider":"router","id":"rich","display_name":"Rich","reasoning":true,""" +
                """"input":["text","image"],"context_window":128000,"max_output_tokens":8192,""" +
                """"cost":{"input":1.5,"output":6,"cacheRead":0.3}},""" +
                """{"provider":"openai","id":"plain"}""" +
                """]}}""",
        )
        advanceUntilIdle()

        val rich = viewModel.state.value.availableModels[0]
        assertEquals("Rich", rich.headline)
        assertEquals(true, rich.reasoning)
        assertEquals(listOf("text", "image"), rich.inputModalities)
        assertEquals(true, rich.supportsVision)
        assertEquals(128000L, rich.contextWindow)
        assertEquals(8192L, rich.maxOutputTokens)
        assertEquals(1.5, rich.cost?.input)
        assertEquals(0.3, rich.cost?.cacheRead)

        val plain = viewModel.state.value.availableModels[1]
        assertEquals(null, plain.reasoning)
        assertEquals(emptyList<String>(), plain.inputModalities)
        assertEquals(false, plain.supportsVision)
        assertEquals(null, plain.contextWindow)
        assertEquals(null, plain.cost)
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

    @Test
    fun bangBashRunsCommandAndRecordsResult() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.sendPrompt("!printf hi")

        val running = viewModel.state.value.timeline
            .filterIsInstance<ChatTimelineItem.BashResult>()
            .single()
        assertEquals(true, running.running)
        assertEquals("printf hi", running.command)
        assertEquals(true, viewModel.state.value.bashRunning)

        backend.frames.emit(
            """{"type":"response","id":"req_1","command":"bash","success":true,""" +
                """"data":{"output":"hi","exitCode":0}}""",
        )
        advanceUntilIdle()

        assertEquals(
            true,
            backend.sent.any { it.contains("\"type\":\"bash\"") && it.contains("printf hi") },
        )
        val done = viewModel.state.value.timeline
            .filterIsInstance<ChatTimelineItem.BashResult>()
            .single()
        assertEquals(false, done.running)
        assertEquals("hi", done.output)
        assertEquals(0, done.exitCode ?: -1)
        assertEquals(false, done.isError)
        assertEquals(false, viewModel.state.value.bashRunning)
    }

    @Test
    fun tripleBangKeepsLeadingBangInCommand() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.sendPrompt("!!!printf hi")
        runCurrent()

        val running = viewModel.state.value.timeline
            .filterIsInstance<ChatTimelineItem.BashResult>()
            .single()
        assertEquals("!printf hi", running.command)
        assertEquals(true, running.excludedFromContext)
        val wire = backend.sent.last { it.contains("\"type\":\"bash\"") }
        assertTrue(wire.contains("\"command\":\"!printf hi\""))
        assertTrue(wire.contains("\"excludeFromContext\":true"))
    }

    @Test
    fun slashThinkingSetsLevel() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.sendPrompt("/thinking high")
        advanceUntilIdle()

        assertEquals("high", viewModel.state.value.thinkingLevel)
        assertEquals(
            true,
            backend.sent.any {
                it.contains("\"type\":\"set_thinking_level\"") && it.contains("\"level\":\"high\"")
            },
        )
    }

    @Test
    fun slashCompactRequestsCompactionAndEndClears() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()
        viewModel.sendPrompt("/compact tighten context")
        runCurrent()

        assertEquals(true, viewModel.state.value.compacting)
        val compact = backend.sent.last { it.contains("\"type\":\"compact\"") }
        assertEquals(true, compact.contains("tighten context"))
        val requestId = Regex("\"id\":\"(req_\\d+)\"")
            .find(compact)?.groupValues?.get(1)
        assertNotNull("compact must carry a request id", requestId)

        backend.frames.emit(
            """{"type":"response","id":"$requestId","command":"compact","success":true}""",
        )
        advanceUntilIdle()

        assertEquals(false, viewModel.state.value.compacting)
        assertEquals("Session compacted", viewModel.state.value.notice)
    }

    @Test
    fun autoCompactionFramesToggleCompacting() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        backend.frames.emit("""{"type":"auto_compaction_start"}""")
        advanceUntilIdle()
        assertEquals(true, viewModel.state.value.compacting)

        backend.frames.emit("""{"type":"auto_compaction_end","success":true}""")
        advanceUntilIdle()
        assertEquals(false, viewModel.state.value.compacting)
        assertEquals("Context compacted", viewModel.state.value.notice)

        backend.frames.emit("""{"type":"auto_compaction_start"}""")
        advanceUntilIdle()
        assertEquals(true, viewModel.state.value.compacting)

        backend.frames.emit(
            """{"type":"auto_compaction_end","success":false,"errorMessage":"context too large"}""",
        )
        advanceUntilIdle()
        assertEquals(false, viewModel.state.value.compacting)
        assertEquals("Compaction failed: context too large", viewModel.state.value.notice)
    }

    @Test
    fun subagentFramesUpsertLifecycle() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        backend.frames.emit(
            """{"type":"subagent_lifecycle","payload":{""" +
                """"id":"sa-1","agent":"researcher","description":"digging","task":"scan","status":"started"}}""",
        )
        advanceUntilIdle()
        val started = viewModel.state.value.subagents.single()
        assertEquals("sa-1", started.id)
        assertEquals("researcher", started.name)
        assertEquals("running", started.status)
        assertEquals("digging", started.message)
        assertEquals(true, started.running)

        backend.frames.emit(
            """{"type":"subagent_progress","payload":{""" +
                """"agent":"researcher","task":"scan","assignment":"read files",""" +
                """"progress":{"id":"sa-1","status":"running","description":"reading files"}}}""",
        )
        advanceUntilIdle()
        val updated = viewModel.state.value.subagents.single()
        assertEquals("sa-1", updated.id)
        assertEquals("researcher", updated.name)
        assertEquals("reading files", updated.message)
        assertEquals(true, updated.running)

        backend.frames.emit(
            """{"type":"subagent_lifecycle","payload":{""" +
                """"id":"sa-1","agent":"researcher","task":"scan","status":"completed"}}""",
        )
        advanceUntilIdle()
        val ended = viewModel.state.value.subagents.single()
        assertEquals("completed", ended.status)
        assertEquals(false, ended.running)
    }

    @Test
    fun sessionStatsPopulatesNestedTokens() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()
        viewModel.loadStats()
        runCurrent()
        val requestId = Regex("\"id\":\"(req_\\d+)\"")
            .find(backend.sent.last { it.contains("\"type\":\"get_session_stats\"") })
            ?.groupValues?.get(1)
        assertNotNull(requestId)

        backend.frames.emit(
            """{"type":"response","id":"$requestId","command":"get_session_stats","success":true,""" +
                """"data":{"tokens":{"input":12,"output":34}}}""",
        )
        advanceUntilIdle()
        val stats = requireNotNull(viewModel.state.value.sessionStats)
        assertEquals(12L, stats.tokensIn)
        assertEquals(34L, stats.tokensOut)
    }

    @Test
    fun cancelledBashResultMarksError() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.sendPrompt("!printf partial")

        backend.frames.emit(
            """{"type":"response","id":"req_1","command":"bash","success":true,""" +
                """"data":{"cancelled":true,"output":"partial"}}""",
        )
        advanceUntilIdle()

        val result = viewModel.state.value.timeline
            .filterIsInstance<ChatTimelineItem.BashResult>()
            .single()
        assertEquals(false, result.running)
        assertEquals(true, result.isError)
        assertEquals("partial (cancelled)", result.output)
        assertEquals(false, viewModel.state.value.bashRunning)
    }

    @Test
    fun stateSnapshotParsesContextUsageAndQueue() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        backend.stateResult = """
            {"isStreaming":false,
             "contextUsage":{"usedTokens":50000,"maxTokens":200000},
             "isCompacting":true,
             "autoCompactionEnabled":false,
             "queuedMessageCount":3}
        """.trimIndent()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        val state = viewModel.state.value
        assertEquals(50_000L, state.contextUsage?.usedTokens)
        assertEquals(200_000L, state.contextUsage?.maxTokens)
        assertEquals(0.25f, state.contextUsage?.fraction ?: 0f, 0.001f)
        assertEquals(true, state.compacting)
        assertEquals(false, state.autoCompaction)
        assertEquals(3, state.queuedCount)
    }

    @Test
    fun sendPromptForwardsAttachedImage() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.attachImage(
            uri = "content://photo/1",
            mimeType = "image/png",
            fileName = "photo.png",
            dataUrl = "data:image/png;base64,QUJD",
        )
        assertEquals(1, viewModel.state.value.pendingImages.size)

        viewModel.sendPrompt("describe this")
        advanceUntilIdle()

        assertEquals(0, viewModel.state.value.pendingImages.size)
        val prompt = backend.sent.last { it.contains("\"type\":\"prompt\"") }
        assertEquals(true, prompt.contains("\"mimeType\":\"image/png\""))
        assertEquals(true, prompt.contains("\"data\":\"QUJD\""))

        viewModel.attachImage(
            uri = "content://photo/2",
            mimeType = "image/jpeg",
            dataUrl = "data:image/jpeg;base64,REVG",
        )
        viewModel.steer("adjust")
        advanceUntilIdle()

        val steer = backend.sent.last { it.contains("\"type\":\"steer\"") }
        assertEquals(true, steer.contains("\"data\":\"REVG\""))
    }

    @Test
    fun todoPhasesAreParsedFromState() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        backend.stateResult = """
            {"isStreaming":false,
             "todoPhases":[
                {"name":"Ship",
                 "tasks":[
                    {"content":"write code","status":"in_progress"},
                    {"content":"run tests","status":"completed"},
                    {"content":"deploy","status":"blocked","blocker":"waiting for review"}
                 ]}
             ]}
        """.trimIndent()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        val phases = viewModel.state.value.todoPhases
        assertEquals(1, phases.size)
        assertEquals("Ship", phases.single().name)
        val tasks = phases.single().tasks
        assertEquals(3, tasks.size)
        assertEquals("in_progress", tasks[0].status)
        assertEquals("completed", tasks[1].status)
        assertEquals("blocked", tasks[2].status)
        assertEquals("waiting for review", tasks[2].blocker)
    }

    @Test
    fun todoToolEndRefreshesTodoPhases() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()
        assertEquals(0, viewModel.state.value.todoPhases.size)

        backend.stateResult = """{"isStreaming":false}"""
        backend.frames.emit(
            """{"type":"tool_execution_end","toolCallId":"tc-1","toolName":"todo","isError":false,""" +
                """"result":{"content":[{"type":"text","text":"ok"}],"details":{"phases":[""" +
                """{"name":"Next","tasks":[{"content":"ship it","status":"in_progress"}]}]}}}""",
        )
        advanceUntilIdle()

        val phases = viewModel.state.value.todoPhases
        assertEquals("Next", phases.single().name)
        assertEquals("in_progress", phases.single().tasks.single().status)
    }

    @Test
    fun messageSnapshotRestoresTodoPhases() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        backend.stateResult = """
            {"isStreaming":false,"todoPhases":[
                {"name":"Stale","tasks":[{"content":"old","status":"pending"}]}
            ]}
        """.trimIndent()
        backend.messagesResult = """
            {"messages":[
                {"role":"assistant","content":"working"},
                {"role":"toolResult","toolCallId":"tc-1","toolName":"todo","isError":false,
                 "content":[{"type":"text","text":"ok"}],
                 "details":{"phases":[
                    {"name":"History","tasks":[{"content":"restore","status":"completed"}]}
                 ]}}
            ]}
        """.trimIndent()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        val phases = viewModel.state.value.todoPhases
        assertEquals("History", phases.single().name)
        assertEquals("completed", phases.single().tasks.single().status)

        viewModel.refresh()
        advanceUntilIdle()
        assertEquals("History", viewModel.state.value.todoPhases.single().name)
    }

    @Test
    fun cycleModelUpdatesModelAndThinkingLevel() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.cycleModel()
        runCurrent()
        val requestId = requestIdFor(backend, "cycle_model")
        assertNotNull("cycle_model must carry a request id", requestId)
        backend.frames.emit(
            """{"type":"response","id":"$requestId","command":"cycle_model","success":true,""" +
                """"data":{"model":{"provider":"anthropic","id":"claude-sonnet-4"},""" +
                """"thinkingLevel":"high","isScoped":false}}""",
        )
        advanceUntilIdle()

        assertEquals("anthropic/claude-sonnet-4", viewModel.state.value.currentModel)
        assertEquals("high", viewModel.state.value.thinkingLevel)
    }

    @Test
    fun cycleModelWithNullThinkingLevelClearsIt() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        backend.stateResult = """{"isStreaming":false,"thinkingLevel":"high"}"""
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()
        assertEquals("high", viewModel.state.value.thinkingLevel)

        viewModel.cycleModel()
        runCurrent()
        val requestId = requestIdFor(backend, "cycle_model")
        assertNotNull("cycle_model must carry a request id", requestId)
        backend.frames.emit(
            """{"type":"response","id":"$requestId","command":"cycle_model","success":true,""" +
                """"data":{"model":{"provider":"openai","id":"gpt-5"},"thinkingLevel":null,"isScoped":false}}""",
        )
        advanceUntilIdle()

        assertEquals("openai/gpt-5", viewModel.state.value.currentModel)
        assertEquals(null, viewModel.state.value.thinkingLevel)
    }

    @Test
    fun fastModeCommandUpdatesState() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.setFastMode(true)
        runCurrent()
        val requestId = requestIdFor(backend, "set_fast_mode")
        assertNotNull("set_fast_mode must carry a request id", requestId)
        backend.frames.emit(
            """{"type":"response","id":"$requestId","command":"set_fast_mode","success":true,""" +
                """"data":{"enabled":true,"active":true}}""",
        )
        advanceUntilIdle()

        assertEquals(true, viewModel.state.value.fastModeEnabled)
        assertEquals(true, viewModel.state.value.fastModeActive)
        assertEquals(true, viewModel.state.value.notice?.contains("enabled") == true)
    }

    @Test
    fun queueModeCommandsUpdateState() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.setSteeringMode("one-at-a-time")
        viewModel.setFollowUpMode("all")
        viewModel.setInterruptMode("wait")
        advanceUntilIdle()

        assertEquals("one-at-a-time", viewModel.state.value.steeringMode)
        assertEquals("all", viewModel.state.value.followUpMode)
        assertEquals("wait", viewModel.state.value.interruptMode)
        assertEquals(
            true,
            backend.sent.any {
                it.contains("\"type\":\"set_steering_mode\"") &&
                    it.contains("\"mode\":\"one-at-a-time\"")
            },
        )
        assertEquals(
            true,
            backend.sent.any {
                it.contains("\"type\":\"set_follow_up_mode\"") && it.contains("\"mode\":\"all\"")
            },
        )
        assertEquals(
            true,
            backend.sent.any {
                it.contains("\"type\":\"set_interrupt_mode\"") && it.contains("\"mode\":\"wait\"")
            },
        )
    }

    @Test
    fun autoRetryToggleUpdatesState() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()
        assertEquals(true, viewModel.state.value.autoRetry)

        viewModel.setAutoRetry(false)
        advanceUntilIdle()

        assertEquals(false, viewModel.state.value.autoRetry)
        assertEquals(
            true,
            backend.sent.any {
                it.contains("\"type\":\"set_auto_retry\"") && it.contains("\"enabled\":false")
            },
        )
    }

    @Test
    fun autoRetryStartTracksStateAndAbortClearsIt() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        backend.frames.emit(
            """{"type":"auto_retry_start","attempt":2,"maxAttempts":4,"delayMs":2000,""" +
                """"errorMessage":"provider 503"}""",
        )
        advanceUntilIdle()

        val state = viewModel.state.value
        assertEquals(true, state.retrying)
        assertEquals(2, state.retryAttempt)
        assertEquals(4, state.retryMaxAttempts)
        assertEquals("provider 503", state.retryError)

        viewModel.abortRetry()
        advanceUntilIdle()

        assertEquals(false, viewModel.state.value.retrying)
        assertEquals(null, viewModel.state.value.retryError)
        assertEquals("Retry aborted", viewModel.state.value.notice)
        assertEquals(true, backend.sent.any { it.contains("\"type\":\"abort_retry\"") })
    }

    @Test
    fun branchMessagesLoadAndBranchToEntry() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.loadBranchMessages()
        runCurrent()
        val listId = requestIdFor(backend, "get_branch_messages")
        assertNotNull("get_branch_messages must carry a request id", listId)
        backend.frames.emit(
            """{"type":"response","id":"$listId","command":"get_branch_messages","success":true,""" +
                """"data":{"messages":[""" +
                """{"entryId":"entry-1","text":"first prompt"},""" +
                """{"entryId":"entry-2","text":"second prompt"}""" +
                """]}}""",
        )
        advanceUntilIdle()

        val branches = viewModel.state.value.branchMessages
        assertEquals(2, branches.size)
        assertEquals("entry-1", branches[0].entryId)
        assertEquals("second prompt", branches[1].text)

        viewModel.branchTo("entry-2")
        runCurrent()
        val branchId = requestIdFor(backend, "branch")
        assertNotNull("branch must carry a request id", branchId)
        backend.frames.emit(
            """{"type":"response","id":"$branchId","command":"branch","success":true,""" +
                """"data":{"text":"second prompt","cancelled":false}}""",
        )
        advanceUntilIdle()

        assertEquals(0, viewModel.state.value.branchMessages.size)
        assertEquals("Branched to selected message", viewModel.state.value.notice)
        assertEquals(
            true,
            backend.sent.any {
                it.contains("\"type\":\"branch\"") && it.contains("\"entryId\":\"entry-2\"")
            },
        )
    }

    @Test
    fun openSubagentTranscriptParsesMessages() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.openSubagentTranscript("sa-1")
        runCurrent()
        val requestId = requestIdFor(backend, "get_subagent_messages")
        assertNotNull("get_subagent_messages must carry a request id", requestId)
        backend.frames.emit(
            """{"type":"response","id":"$requestId","command":"get_subagent_messages","success":true,""" +
                """"data":{"sessionFile":"/tmp/sa-1.jsonl","fromByte":0,"nextByte":42,"reset":false,""" +
                """"entries":[],"messages":[{"role":"assistant","content":"hello from subagent"}]}}""",
        )
        advanceUntilIdle()

        val transcript = requireNotNull(viewModel.state.value.subagentTranscript)
        assertEquals("/tmp/sa-1.jsonl", transcript.sessionFile)
        assertEquals(42L, transcript.nextByte)
        assertEquals("hello from subagent", transcript.messages.single().text)
        assertEquals(false, viewModel.state.value.subagentTranscriptLoading)

        viewModel.closeSubagentTranscript()
        assertEquals(null, viewModel.state.value.subagentTranscript)
    }

    @Test
    fun openUrlRequestOnlyAcceptsHttps() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        backend.frames.emit(
            """{"type":"extension_ui_request","id":"url-1","method":"open_url","url":"http://insecure.example"}""",
        )
        advanceUntilIdle()
        assertEquals(null, viewModel.state.value.pendingOpenUrl)

        backend.frames.emit(
            """{"type":"extension_ui_request","id":"url-2","method":"open_url",""" +
                """"url":"https://secure.example/login"}""",
        )
        advanceUntilIdle()
        assertEquals("https://secure.example/login", viewModel.state.value.pendingOpenUrl)

        viewModel.dismissOpenUrl()
        assertEquals(null, viewModel.state.value.pendingOpenUrl)
    }

    @Test
    fun abortAndPromptEchoesAndSendsCommand() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.abortAndPrompt("new goal")
        assertEquals(
            "new goal",
            viewModel.state.value.messages.last { it.role == "user" }.text,
        )
        advanceUntilIdle()

        assertEquals(
            true,
            backend.sent.any {
                it.contains("\"type\":\"abort_and_prompt\"") && it.contains("\"message\":\"new goal\"")
            },
        )
    }

    @Test
    fun messagesPageReplacesOnFirstPageAppendsOnNextAndClearsOnFailure() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            backend.messagesResult = """{"messages":[{"role":"user","content":"snapshot-only"}]}"""
            val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
            advanceUntilIdle()
            assertEquals(listOf("snapshot-only"), viewModel.state.value.messages.map { it.text })

            // cursor == null: the first page replaces the older snapshot.
            viewModel.loadMessagesPage()
            runCurrent()
            val firstRequest = requestIdFor(backend, "get_messages_page")
            assertNotNull("get_messages_page must carry a request id", firstRequest)
            backend.frames.emit(
                """{"type":"response","id":"$firstRequest","command":"get_messages_page","success":true,""" +
                    """"data":{"messages":[""" +
                    """{"role":"user","content":"page-1","timestamp":1},""" +
                    """{"role":"assistant","content":"page-2","timestamp":2}""" +
                    """],"nextCursor":"cursor-1","totalMessages":4}}""",
            )
            advanceUntilIdle()

            var state = viewModel.state.value
            assertEquals(listOf("page-1", "page-2"), state.messages.map { it.text })
            assertEquals("cursor-1", state.messagesNextCursor)
            assertEquals(4, state.totalMessagesCount)
            assertEquals(false, state.loadingMessagesPage)

            // cursor != null: the next page appends.
            viewModel.loadNextMessagesPage()
            runCurrent()
            val secondRequest = requestIdFor(backend, "get_messages_page")
            assertNotNull("next page must carry a request id", secondRequest)
            val secondCommand = backend.sent.last { it.contains("\"type\":\"get_messages_page\"") }
            assertEquals(true, secondCommand.contains("\"cursor\":\"cursor-1\""))
            backend.frames.emit(
                """{"type":"response","id":"$secondRequest","command":"get_messages_page","success":true,""" +
                    """"data":{"messages":[""" +
                    """{"role":"user","content":"page-3","timestamp":3},""" +
                    """{"role":"assistant","content":"page-4","timestamp":4}""" +
                    """],"totalMessages":4}}""",
            )
            advanceUntilIdle()

            state = viewModel.state.value
            assertEquals(
                listOf("page-1", "page-2", "page-3", "page-4"),
                state.messages.map { it.text },
            )
            assertEquals(null, state.messagesNextCursor)
            assertEquals(4, state.totalMessagesCount)

            // Stale cursor: clear paging state and fall back to a snapshot refresh.
            viewModel.loadMessagesPage("stale-cursor")
            runCurrent()
            val staleRequest = requestIdFor(backend, "get_messages_page")
            assertNotNull("stale page must carry a request id", staleRequest)
            backend.frames.emit(
                """{"type":"response","id":"$staleRequest","command":"get_messages_page","success":false,""" +
                    """"error":"RPC message cursor is stale","code":"stale_cursor"}""",
            )
            advanceUntilIdle()

            state = viewModel.state.value
            assertEquals(null, state.messagesNextCursor)
            assertEquals(false, state.loadingMessagesPage)
            assertEquals(listOf("snapshot-only"), state.messages.map { it.text })

            // Non-stale failure: also clears paging state and surfaces the error.
            viewModel.loadMessagesPage()
            runCurrent()
            val retryRequest = requestIdFor(backend, "get_messages_page")
            assertNotNull("retry page must carry a request id", retryRequest)
            backend.frames.emit(
                """{"type":"response","id":"$retryRequest","command":"get_messages_page","success":true,""" +
                    """"data":{"messages":[],"nextCursor":"cursor-2","totalMessages":1}}""",
            )
            advanceUntilIdle()
            assertEquals("cursor-2", viewModel.state.value.messagesNextCursor)

            viewModel.loadNextMessagesPage()
            runCurrent()
            val failedRequest = requestIdFor(backend, "get_messages_page")
            assertNotNull("failing page must carry a request id", failedRequest)
            backend.frames.emit(
                """{"type":"response","id":"$failedRequest","command":"get_messages_page","success":false,""" +
                    """"error":"message page rejected"}""",
            )
            advanceUntilIdle()

            state = viewModel.state.value
            assertEquals("cursor-2", state.messagesNextCursor)
            assertEquals(false, state.loadingMessagesPage)
            assertEquals(true, state.error?.contains("message page rejected") == true)
        }

    @Test
    fun pageResponsesAreDiscardedAfterPagingReset() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        backend.messagesResult = """{"messages":[{"role":"user","content":"snapshot"}]}"""
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        suspend fun assertDiscarded(reset: suspend () -> Unit) {
            viewModel.loadMessagesPage()
            runCurrent()
            val request = requestIdFor(backend, "get_messages_page")
            assertNotNull("page must carry a request id", request)
            reset()
            runCurrent()
            backend.frames.emit(
                """{"type":"response","id":"$request","command":"get_messages_page","success":true,""" +
                    """"data":{"messages":[{"role":"user","content":"stale-page","timestamp":999}],""" +
                    """"nextCursor":"old-cursor","totalMessages":2}}""",
            )
            advanceUntilIdle()

            val state = viewModel.state.value
            assertEquals(listOf("snapshot"), state.messages.map { it.text })
            assertEquals(null, state.messagesNextCursor)
            assertEquals(false, state.loadingMessagesPage)
        }

        assertDiscarded { viewModel.refresh() }
        assertDiscarded { viewModel.sendPrompt("/new") }
        assertDiscarded { backend.frames.emit("""{"type":"ready"}""") }
    }

    @Test
    fun inFlightPageIsDiscardedWhenPromptIsSent() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        backend.messagesResult = """{"messages":[{"role":"user","content":"snapshot"}]}"""
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.loadMessagesPage()
        runCurrent()
        val request = requestIdFor(backend, "get_messages_page")
        assertNotNull("page must carry a request id", request)

        viewModel.sendPrompt("hello")
        runCurrent()

        backend.frames.emit(
            """{"type":"response","id":"$request","command":"get_messages_page","success":true,""" +
                """"data":{"messages":[{"role":"user","content":"stale-page","timestamp":777}],""" +
                """"nextCursor":"old-cursor","totalMessages":2}}""",
        )
        advanceUntilIdle()

        val state = viewModel.state.value
        assertEquals(true, state.messages.any { it.text == "hello" })
        assertEquals(false, state.messages.any { it.text == "stale-page" })
        assertEquals(null, state.messagesNextCursor)
        assertEquals(false, state.loadingMessagesPage)
    }

    @Test
    fun pageRequestsAreRefusedWhileStreamingAndBusyFailuresKeepCursor() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
            advanceUntilIdle()

            viewModel.loadMessagesPage()
            runCurrent()
            val firstRequest = requestIdFor(backend, "get_messages_page")
            assertNotNull("first page must carry a request id", firstRequest)
            backend.frames.emit(
                """{"type":"response","id":"$firstRequest","command":"get_messages_page","success":true,""" +
                    """"data":{"messages":[{"role":"user","content":"one","timestamp":1}],""" +
                    """"nextCursor":"cursor-1","totalMessages":3}}""",
            )
            advanceUntilIdle()
            assertEquals("cursor-1", viewModel.state.value.messagesNextCursor)

            // Start the next page, then begin streaming before it fails.
            viewModel.loadNextMessagesPage()
            runCurrent()
            val busyRequest = requestIdFor(backend, "get_messages_page")
            assertNotNull("next page must carry a request id", busyRequest)
            backend.frames.emit(
                """{"type":"message_start","message":{"role":"assistant","content":"working"}}""",
            )
            runCurrent()
            assertEquals(true, viewModel.state.value.streaming)

            backend.frames.emit(
                """{"type":"response","id":"$busyRequest","command":"get_messages_page","success":false,""" +
                    """"error":"session_busy"}""",
            )
            advanceUntilIdle()

            val state = viewModel.state.value
            assertEquals(true, state.streaming)
            assertEquals("cursor-1", state.messagesNextCursor)
            assertEquals(false, state.loadingMessagesPage)
            assertEquals("session_busy", state.error)

            // A fresh page load is refused while the turn is streaming.
            val sentBefore = backend.sent.count { it.contains("\"type\":\"get_messages_page\"") }
            viewModel.loadMessagesPage()
            runCurrent()
            assertEquals(
                sentBefore,
                backend.sent.count { it.contains("\"type\":\"get_messages_page\"") },
            )
        }

    @Test
    fun toolSummariesExtractEditPathAndCollapseNewlines() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
            advanceUntilIdle()

            backend.frames.emit(
                """{"type":"tool_execution_start","toolCallId":"tc-edit","toolName":"edit",""" +
                    """"args":"[example.txt#9788]\nPUT new content"}""",
            )
            backend.frames.emit(
                """{"type":"tool_execution_start","toolCallId":"tc-bash","toolName":"bash",""" +
                    """"args":{"command":"echo one\ntwo"}}""",
            )
            backend.frames.emit(
                """{"type":"tool_execution_start","toolCallId":"tc-read","toolName":"read",""" +
                    """"args":{"path":"src/Foo.kt","oldText":"a"}}""",
            )
            advanceUntilIdle()

            val tools = viewModel.state.value.timeline
                .filterIsInstance<ChatTimelineItem.Tool>()
                .associateBy { it.tool.id }
            assertEquals("example.txt", tools.getValue("tc-edit").tool.argsSummary)
            assertEquals("echo one two", tools.getValue("tc-bash").tool.argsSummary)
            assertEquals("src/Foo.kt", tools.getValue("tc-read").tool.argsSummary)
        }

    @Test
    fun messageEndParsesUsageMetrics() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        backend.frames.emit(
            """{"type":"message_end","message":{"role":"assistant",""" +
                """"content":[{"type":"text","text":"finished"}],""" +
                """"usage":{"input":120,"output":45,"cacheRead":7,"totalTokens":172},""" +
                """"durationMs":1500}}""",
        )
        advanceUntilIdle()

        val message = viewModel.state.value.messages.single()
        assertEquals("finished", message.text)
        assertEquals(120L, message.tokensIn)
        assertEquals(45L, message.tokensOut)
        assertEquals(7L, message.cacheRead)
        assertEquals(1500L, message.durationMs)
        assertEquals(30.0, message.tokensPerSecond ?: 0.0, 0.001)
    }

    @Test
    fun messageEndWithoutUsageKeepsMetricsNull() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        backend.frames.emit(
            """{"type":"message_end","message":{"role":"assistant",""" +
                """"content":[{"type":"text","text":"no usage"}]}}""",
        )
        advanceUntilIdle()

        val message = viewModel.state.value.messages.single()
        assertEquals("no usage", message.text)
        assertEquals(null, message.tokensIn)
        assertEquals(null, message.tokensOut)
        assertEquals(null, message.cacheRead)
        assertEquals(null, message.durationMs)
        assertEquals(null, message.tokensPerSecond)
    }

    @Test
    fun slashSuggestionsCarryContextHintsAndRuntimeSources() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            backend.stateResult =
                """{"isStreaming":false,"model":{"provider":"openai","id":"gpt-5"},""" +
                    """"thinkingLevel":"high","fastModeEnabled":true}"""
            val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
            advanceUntilIdle()

            val commands = viewModel.slashSuggestions("/")
            assertEquals(true, commands.any { it.name == "model" })
            assertEquals(false, commands.any { it.name == "login" })
            assertEquals("openai/gpt-5", commands.first { it.name == "model" }.trailingHint)

            assertEquals("high", viewModel.slashSuggestions("/thinking").single().trailingHint)
            assertEquals(
                "openai/gpt-5",
                viewModel.slashSuggestions("/cycle-model").single().trailingHint,
            )
            assertEquals("on", viewModel.slashSuggestions("/fast").single().trailingHint)
            assertEquals("on", viewModel.slashSuggestions("/retry").single().trailingHint)
            assertEquals(true, viewModel.slashSuggestions("/model gpt-5").isEmpty())
            assertEquals(true, viewModel.slashSuggestions("/login").isEmpty())

            backend.frames.emit(
                """{"type":"response","command":"get_available_commands","success":true,""" +
                    """"data":{"commands":[{"name":"deploy","description":"Deploy","source":"skill"}]}}""",
            )
            advanceUntilIdle()

            assertEquals("skill", viewModel.slashSuggestions("/deploy").single().trailingHint)
        }

    @Test
    fun queueShorthandRoutesSteerAndFollowUp() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
            advanceUntilIdle()

            viewModel.submit("-> focus on tests")
            viewModel.submit("=> then run them")
            runCurrent()

            val wire = backend.sent.joinToString("\n")
            assertEquals(true, wire.contains("\"type\":\"steer\""))
            assertEquals(true, wire.contains("\"message\":\"focus on tests\""))
            assertEquals(true, wire.contains("\"type\":\"follow_up\""))
            assertEquals(true, wire.contains("\"message\":\"then run them\""))
        }

    @Test
    fun assistantMessageParsesStopReasonAndCacheWrite() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
            advanceUntilIdle()

            backend.frames.emit(
                """{"type":"message_end","message":{"id":"m1","role":"assistant","content":"done",""" +
                    """"stopReason":"length","usage":{"cacheWrite":12}}}""",
            )
            advanceUntilIdle()

            val message = viewModel.state.value.messages.single()
            assertEquals("length", message.stopReason)
            assertEquals(12L, message.cacheWrite)
        }

    @Test
    fun dismissedBtwIgnoresLateResponse() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
            advanceUntilIdle()

            viewModel.askBtw("why?")
            runCurrent()
            val request = requestIdFor(backend, "btw")
            assertNotNull("btw must carry a request id", request)

            viewModel.dismissBtw()
            runCurrent()
            backend.frames.emit(
                """{"type":"response","id":"$request","command":"btw","success":true,""" +
                    """"data":{"answer":"late"}}""",
            )
            advanceUntilIdle()

            assertEquals(null, viewModel.state.value.btw)
        }

    @Test
    fun branchToUserMessagePrefillsComposerDraft() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
            advanceUntilIdle()

            viewModel.loadBranchMessages()
            runCurrent()
            val listId = requestIdFor(backend, "get_branch_messages")
            assertNotNull("branch list must carry a request id", listId)
            backend.frames.emit(
                """{"type":"response","id":"$listId","command":"get_branch_messages","success":true,""" +
                    """"data":{"messages":[{"entryId":"e1","role":"user","text":"earlier ask"}]}}""",
            )
            advanceUntilIdle()

            viewModel.branchTo("e1")
            runCurrent()
            val branchId = requestIdFor(backend, "branch")
            assertNotNull("branch must carry a request id", branchId)
            backend.frames.emit(
                """{"type":"response","id":"$branchId","command":"branch","success":true}""",
            )
            advanceUntilIdle()

            assertEquals("earlier ask", viewModel.state.value.composerDraft)
            assertEquals(true, viewModel.state.value.composerDraftSeq > 0L)
        }

    @Test
    fun insertComposerTextQueuesAppendWithoutTouchingDraft() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
            advanceUntilIdle()

            viewModel.insertComposerText("@feature/a.kt ")
            viewModel.insertComposerText("@feature/b.kt")
            advanceUntilIdle()

            assertEquals("@feature/a.kt @feature/b.kt", viewModel.state.value.pendingComposerAppend)
            assertEquals("", viewModel.state.value.composerDraft)
            viewModel.consumePendingComposerAppend()
            assertEquals(null, viewModel.state.value.pendingComposerAppend)
        }

    @Test
    fun branchFromMessageResolvesSyntheticIdByUserText() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
            advanceUntilIdle()

            viewModel.branchFromMessage(
                ChatMessage(id = "msg-0", role = "user", text = "earlier ask"),
            )
            runCurrent()
            val listId = requestIdFor(backend, "get_branch_messages")
            assertNotNull(listId)
            backend.frames.emit(
                """{"type":"response","id":"$listId","command":"get_branch_messages","success":true,""" +
                    """"data":{"messages":[{"entryId":"e1","role":"user","text":"earlier ask"}]}}""",
            )
            runCurrent()
            val branchId = requestIdFor(backend, "branch")
            assertNotNull(branchId)
            assertTrue(
                backend.sent.any {
                    it.contains("\"type\":\"branch\"") && it.contains("\"entryId\":\"e1\"")
                },
            )
            backend.frames.emit(
                """{"type":"response","id":"$branchId","command":"branch","success":true}""",
            )
            advanceUntilIdle()
        }

    @Test
    fun sessionChangeClearsBranchMessages() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        backend.stateResult = """{"isStreaming":false,"sessionId":"s1"}"""
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.loadBranchMessages()
        runCurrent()
        val listId = requestIdFor(backend, "get_branch_messages")
        assertNotNull(listId)
        backend.frames.emit(
            """{"type":"response","id":"$listId","command":"get_branch_messages","success":true,""" +
                """"data":{"messages":[{"entryId":"e1","role":"user","text":"old ask"}]}}""",
        )
        advanceUntilIdle()
        assertEquals(1, viewModel.state.value.branchMessages.size)

        backend.stateResult = """{"isStreaming":false,"sessionId":"s2"}"""
        viewModel.refresh()
        advanceUntilIdle()

        assertTrue(viewModel.state.value.branchMessages.isEmpty())
    }

    @Test
    fun branchFromMessageDoesNotUseStalePointsAfterSessionChange() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            backend.stateResult = """{"isStreaming":false,"sessionId":"s1"}"""
            val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
            advanceUntilIdle()

            viewModel.loadBranchMessages()
            runCurrent()
            val listId = requestIdFor(backend, "get_branch_messages")
            assertNotNull(listId)
            backend.frames.emit(
                """{"type":"response","id":"$listId","command":"get_branch_messages","success":true,""" +
                    """"data":{"messages":[{"entryId":"e1","role":"user","text":"old ask"}]}}""",
            )
            advanceUntilIdle()

            backend.stateResult = """{"isStreaming":false,"sessionId":"s2"}"""
            viewModel.refresh()
            advanceUntilIdle()

            viewModel.branchFromMessage(
                ChatMessage(id = "msg-0", role = "user", text = "old ask"),
            )
            runCurrent()
            assertTrue(
                "stale entry id must not be branched",
                backend.sent.none { it.contains("\"type\":\"branch\"") },
            )
            val freshListId = requestIdFor(backend, "get_branch_messages")
            assertNotNull(freshListId)
            backend.frames.emit(
                """{"type":"response","id":"$freshListId","command":"get_branch_messages","success":true,""" +
                    """"data":{"messages":[]}}""",
            )
            advanceUntilIdle()

            assertTrue(backend.sent.none { it.contains("\"type\":\"branch\"") })
            assertTrue(viewModel.state.value.branchPickerRequested)
        }

    @Test
    fun switchSessionResponseClearsBranchMessages() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        backend.stateResult = """{"isStreaming":false,"sessionId":"s1"}"""
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.loadBranchMessages()
        runCurrent()
        val listId = requestIdFor(backend, "get_branch_messages")
        assertNotNull(listId)
        backend.frames.emit(
            """{"type":"response","id":"$listId","command":"get_branch_messages","success":true,""" +
                """"data":{"messages":[{"entryId":"e1","role":"user","text":"old ask"}]}}""",
        )
        advanceUntilIdle()
        assertEquals(1, viewModel.state.value.branchMessages.size)

        backend.frames.emit(
            """{"type":"response","command":"switch_session","success":true}""",
        )
        advanceUntilIdle()

        assertTrue(viewModel.state.value.branchMessages.isEmpty())
    }

    @Test
    fun forkResponseTriggersRefresh() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()
        val before = backend.messagesCalls

        backend.frames.emit(
            """{"type":"response","command":"fork","success":true,"data":{"path":"/s/fork.jsonl"}}""",
        )
        advanceUntilIdle()

        assertTrue(backend.messagesCalls > before)
    }

    @Test
    fun switchSessionResponseTriggersRefresh() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()
        val before = backend.messagesCalls

        backend.frames.emit(
            """{"type":"response","command":"switch_session","success":true,"data":{"cwd":"/s"}}""",
        )
        advanceUntilIdle()

        assertTrue(backend.messagesCalls > before)
    }

    @Test
    fun doubleBangBashExcludesCommandFromContext() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.sendPrompt("!!printf hi")
        runCurrent()

        val bash = viewModel.state.value.timeline
            .filterIsInstance<ChatTimelineItem.BashResult>()
            .single()
        assertEquals(true, bash.excludedFromContext)
        assertTrue(
            backend.sent.any { command ->
                command.contains("\"type\":\"bash\"") &&
                    command.contains("\"excludeFromContext\":true")
            },
        )
    }

    @Test
    fun singleBangBashStaysInContext() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.sendPrompt("!printf hi")
        runCurrent()

        val bash = viewModel.state.value.timeline
            .filterIsInstance<ChatTimelineItem.BashResult>()
            .single()
        assertEquals(false, bash.excludedFromContext)
        assertTrue(
            backend.sent.any { command ->
                command.contains("\"type\":\"bash\"") &&
                    command.contains("\"excludeFromContext\":false")
            },
        )
    }

    @Test
    fun extendedSlashCommandsRouteInspectorTreeAndStats() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.executeSlashCommand("/mcp")
        runCurrent()
        assertEquals(InspectorSection.MCP, viewModel.state.value.pendingInspectorSection)
        viewModel.consumeInspectorRequest()
        assertNull(viewModel.state.value.pendingInspectorSection)

        viewModel.executeSlashCommand("/skills")
        runCurrent()
        assertEquals(InspectorSection.SKILLS, viewModel.state.value.pendingInspectorSection)

        viewModel.executeSlashCommand("/memory")
        runCurrent()
        assertEquals(InspectorSection.MEMORY, viewModel.state.value.pendingInspectorSection)

        viewModel.executeSlashCommand("/inspector")
        runCurrent()
        assertEquals(InspectorSection.MCP, viewModel.state.value.pendingInspectorSection)
        assertTrue(backend.sent.any { it.contains("\"type\":\"get_inspector\"") })

        viewModel.executeSlashCommand("/tree")
        runCurrent()
        assertTrue(viewModel.state.value.sessionTreeRequested)
        assertTrue(viewModel.state.value.sessionTreeLoading)
        assertTrue(backend.sent.any { it.contains("\"type\":\"get_session_tree\"") })
        viewModel.consumeSessionTreeRequest()
        assertFalse(viewModel.state.value.sessionTreeRequested)

        viewModel.executeSlashCommand("/usage")
        runCurrent()
        assertTrue(viewModel.state.value.statsSheetRequested)
        assertTrue(backend.sent.any { it.contains("\"type\":\"get_session_stats\"") })
        assertTrue(backend.sent.any { it.contains("\"type\":\"get_context_breakdown\"") })
        viewModel.consumeStatsSheetRequest()
        assertFalse(viewModel.state.value.statsSheetRequested)
    }

    @Test
    fun slashForkSendsForkCommand() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.executeSlashCommand("/fork")
        runCurrent()

        assertTrue(backend.sent.any { it.contains("\"type\":\"fork\"") })
    }

    @Test
    fun sessionTreeLoadingClearsAfterTimeout() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.loadSessionTree()
        runCurrent()
        assertTrue(viewModel.state.value.sessionTreeLoading)

        advanceTimeBy(4_001)
        runCurrent()
        assertFalse(viewModel.state.value.sessionTreeLoading)
    }

    @Test
    fun mcpActionsCorrelateByRequestId() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        viewModel.mcpLogin("alpha")
        runCurrent()
        viewModel.mcpLogout("beta")
        runCurrent()

        val alphaRequest = backend.sent.first { it.contains("\"type\":\"mcp_login\"") }
        val betaRequest = backend.sent.first { it.contains("\"type\":\"mcp_logout\"") }
        val alphaId = Regex("\"id\":\"(mcp-\\d+)\"").find(alphaRequest)?.groupValues?.get(1)
        val betaId = Regex("\"id\":\"(mcp-\\d+)\"").find(betaRequest)?.groupValues?.get(1)
        assertNotNull(alphaId)
        assertNotNull(betaId)
        assertEquals("alpha", viewModel.mcpPendingRequestServers[alphaId])
        assertEquals("beta", viewModel.mcpPendingRequestServers[betaId])
        assertEquals(setOf("alpha", "beta"), viewModel.state.value.mcpBusyServers)

        backend.frames.emit(
            """{"type":"response","id":"$alphaId","command":"mcp_login","success":true,""" +
                """"data":{"serverName":"alpha"}}""",
        )
        advanceUntilIdle()

        assertEquals(setOf("beta"), viewModel.state.value.mcpBusyServers)
        assertNull(viewModel.mcpPendingRequestServers[alphaId])
        assertEquals("beta", viewModel.mcpPendingRequestServers[betaId])
    }

    @Test
    fun treeResponsePopulatesEntriesAndBranchSelectionUsesEntryId() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
            advanceUntilIdle()

            viewModel.executeSlashCommand("/tree")
            runCurrent()
            backend.frames.emit(
                """{"type":"response","command":"get_session_tree","success":true,""" +
                    """"data":{"entries":[{"id":"root","label":"Root",""" +
                    """"children":[{"id":"leaf","label":"Leaf"}]}]}}""",
            )
            advanceUntilIdle()

            val root = viewModel.state.value.sessionTree.single()
            assertEquals("root", root.id)
            assertEquals("leaf", root.children.single().id)
            assertFalse(viewModel.state.value.sessionTreeLoading)

            viewModel.branchTo("leaf")
            runCurrent()

            val branch = backend.sent.last { it.contains("\"type\":\"branch\"") }
            assertTrue(branch.contains("\"entryId\":\"leaf\""))
        }

    @Test
    fun inspectorResponseUpdatesWelcomeCounts() = runTest(mainDispatcherRule.dispatcher) {
        val backend = FakeBackend()
        val viewModel = ChatViewModel(AgentRepository(backend, mainDispatcherRule.dispatcher))
        advanceUntilIdle()

        backend.frames.emit(
            """{"type":"response","command":"get_inspector","success":true,""" +
                """"data":{"mcp":{"servers":[{"name":"files","status":"connected"}]},""" +
                """"skills":["review"],"context":{"files":[{"path":"AGENTS.md"}]},""" +
                """"memory":[{"text":"note"}]}}""",
        )
        advanceUntilIdle()

        val inspector = viewModel.state.value.inspector
        assertEquals(1, inspector.mcpServers.size)
        assertEquals(1, inspector.skills.size)
        assertEquals(1, inspector.contextFiles.size)
        assertEquals(1, inspector.memoryEntries.size)
        assertEquals(4, inspector.totalCount)
    }

    private fun requestIdFor(backend: FakeBackend, type: String): String? {
        val command = backend.sent.lastOrNull { it.contains("\"type\":\"$type\"") } ?: return null
        return Regex("\"id\":\"(req_\\d+)\"")
            .find(command)?.groupValues?.get(1)
    }
}
