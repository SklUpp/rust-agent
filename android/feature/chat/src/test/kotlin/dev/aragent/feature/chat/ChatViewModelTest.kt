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
import kotlinx.coroutines.test.runCurrent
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

    private fun requestIdFor(backend: FakeBackend, type: String): String? {
        val command = backend.sent.lastOrNull { it.contains("\"type\":\"$type\"") } ?: return null
        return Regex("\"id\":\"(req_\\d+)\"")
            .find(command)?.groupValues?.get(1)
    }
}
