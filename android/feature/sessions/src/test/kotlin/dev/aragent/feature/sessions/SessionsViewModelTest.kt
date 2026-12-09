package dev.aragent.feature.sessions

import dev.aragent.core.data.rpc.AgentBackend
import dev.aragent.core.data.rpc.AgentRepository
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.rules.TestWatcher
import org.junit.runner.Description
import java.io.File

@OptIn(ExperimentalCoroutinesApi::class)
class SessionsMainDispatcherRule(
    val dispatcher: TestDispatcher = StandardTestDispatcher(),
) : TestWatcher() {
    override fun starting(description: Description) {
        Dispatchers.setMain(dispatcher)
    }

    override fun finished(description: Description) {
        Dispatchers.resetMain()
    }
}

class SessionsViewModelTest {

    @get:Rule
    val mainDispatcherRule = SessionsMainDispatcherRule()

    @get:Rule
    val temp = TemporaryFolder()

    private class FakeBackend : AgentBackend {
        override val frames = MutableSharedFlow<String>(replay = 32, extraBufferCapacity = 32)
        val sent = mutableListOf<String>()
        val responses = mutableMapOf<String, String>()
        val failures = mutableMapOf<String, String>()
        var stateResult = """{"isStreaming":false}"""
        var listSessionsResult = """{"ok":true,"sessions":[]}"""
        var deleteSessionResult: String? = null
        val deletedIds = mutableListOf<String>()
        val moved = mutableListOf<Triple<String, String, String>>()
        val exported = mutableListOf<Triple<String, String, String>>()
        var holdType: String? = null
        private val heldFrames = mutableListOf<String>()

        fun releaseHeld() {
            val pending = heldFrames.toList()
            heldFrames.clear()
            pending.forEach { frames.tryEmit(it) }
        }

        override fun moveSession(
            sessionsDir: String,
            sessionId: String,
            targetCwd: String,
        ): String {
            moved += Triple(sessionsDir, sessionId, targetCwd)
            return """{"ok":true}"""
        }

        override fun exportSessionZip(
            sessionsDir: String,
            sessionId: String,
            outputPath: String,
        ): String {
            exported += Triple(sessionsDir, sessionId, outputPath)
            runCatching { File(outputPath).writeBytes(byteArrayOf(1, 2, 3)) }
            return """{"ok":true}"""
        }

        override fun sendCommand(commandJson: String): String {
            sent += commandJson
            val command = Json.parseToJsonElement(commandJson) as JsonObject
            val type = command["type"]?.jsonPrimitive?.contentOrNull
            val id = command["id"]?.jsonPrimitive?.contentOrNull
            val data = type?.let(responses::get)
            val failure = type?.let(failures::get)
            val frame = buildJsonObject {
                put("type", "response")
                if (id != null) put("id", id)
                if (failure != null) {
                    put("success", false)
                    put("error", failure)
                } else {
                    put("success", true)
                    if (data != null) put("data", Json.parseToJsonElement(data))
                }
            }.toString()
            if (type == holdType) heldFrames += frame else frames.tryEmit(frame)
            return """{"ok":true}"""
        }

        override fun getState(): String = stateResult
        override fun getMessages(): String = """{"messages":[]}"""
        override fun setForegroundActive(active: Boolean) = Unit
        override fun cancelTurn(): String = """{"ok":true}"""
        override fun listSessions(sessionsDir: String): String = listSessionsResult
        override fun deleteSession(sessionsDir: String, sessionId: String): String {
            deletedIds += sessionId
            return deleteSessionResult ?: """{"ok":false,"error":"native delete unavailable"}"""
        }
        override fun startRuntime(configJson: String): String = """{"ok":true}"""
        override fun routerStatus(): String = """{"status":"stopped"}"""
        override fun startRouter(configJson: String): String = """{"status":"running"}"""
        override fun stopRouter(): Int = 0
    }

    @Test
    fun searchAndPinUpdateState() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            viewModel.setSearchQuery("needle")
            assertEquals("needle", viewModel.state.value.searchQuery)

            val path = "/sessions/a.jsonl"
            viewModel.togglePin(path)
            assertTrue(path in viewModel.state.value.pinnedPaths)
            viewModel.togglePin(path)
            assertFalse(path in viewModel.state.value.pinnedPaths)
        }

    @Test
    fun moveActiveSessionCallsNative() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            backend.stateResult = """{"isStreaming":false,"sessionId":"s1"}"""
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            viewModel.moveActiveSession("/tmp/project")
            advanceUntilIdle()
            assertEquals(1, backend.moved.size)
            assertEquals("s1", backend.moved.single().second)
            assertEquals("/tmp/project", backend.moved.single().third)
            assertTrue(viewModel.state.value.status.orEmpty().contains("moved"))
        }

    @Test
    fun exportZipCopiesThenDeletesTempFile() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            backend.stateResult = """{"isStreaming":false,"sessionId":"s1"}"""
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            val captured = mutableListOf<File>()
            viewModel.exportZip { file ->
                captured += file
                assertEquals(3, file.readBytes().size)
            }
            advanceUntilIdle()

            assertEquals(1, backend.exported.size)
            assertEquals("s1", backend.exported.single().second)
            assertEquals(1, captured.size)
            assertFalse(captured.single().exists())
            assertEquals("Saved session zip", viewModel.state.value.status)
            assertEquals(null, viewModel.state.value.error)
            assertFalse(viewModel.state.value.exportingZip)
        }

    @Test
    fun exportZipRetainsTempFileWhenSinkFails() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            backend.stateResult = """{"isStreaming":false,"sessionId":"s1"}"""
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            var tempPath: String? = null
            viewModel.exportZip { file ->
                tempPath = file.absolutePath
                throw java.io.IOException("boom")
            }
            advanceUntilIdle()

            val retained = File(requireNotNull(tempPath))
            assertTrue(retained.exists())
            assertTrue(viewModel.state.value.error.orEmpty().contains(retained.absolutePath))
            assertEquals(null, viewModel.state.value.status)
            assertFalse(viewModel.state.value.exportingZip)
            retained.delete()
        }

    @Test
    fun exportZipGuardSkipsConcurrentRequests() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            backend.stateResult = """{"isStreaming":false,"sessionId":"s1"}"""
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            val sinks = mutableListOf<File>()
            viewModel.exportZip { file -> sinks += file }
            viewModel.exportZip { file -> sinks += file }
            advanceUntilIdle()

            assertEquals(1, backend.exported.size)
            assertEquals(1, sinks.size)
            assertFalse(viewModel.state.value.exportingZip)
        }

    private fun createViewModel(
        backend: FakeBackend,
        sessionsDir: File,
        dispatcher: TestDispatcher,
    ): SessionsViewModel =
        SessionsViewModel(AgentRepository(backend, dispatcher), sessionsDir, dispatcher)

    /** White-box access for seeding states that normal flows no longer produce. */
    @Suppress("UNCHECKED_CAST")
    private fun mutableStateFlow(viewModel: SessionsViewModel): MutableStateFlow<SessionsUiState> {
        val field = SessionsViewModel::class.java.getDeclaredField("_state")
        field.isAccessible = true
        return field.get(viewModel) as MutableStateFlow<SessionsUiState>
    }

    @Test
    fun renameSessionUpdatesStateAndSendsCommand() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            viewModel.renameSession("  Focused  ")
            advanceUntilIdle()

            assertEquals("Focused", viewModel.state.value.sessionName)
            val command = backend.sent.first { it.contains("\"set_session_name\"") }
            assertTrue(command.contains("\"name\":\"Focused\""))
        }

    @Test
    fun deleteSessionRefusesActiveSessionFile() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val sessionsDir = temp.newFolder("sessions")
            val active = File(sessionsDir, "2026-01-01T00-00-00_abc.jsonl")
            active.writeText("""{"type":"session","title":"Active"}""")
            backend.stateResult = buildJsonObject {
                put("isStreaming", false)
                put("sessionFile", active.absolutePath)
            }.toString()
            val viewModel = createViewModel(backend, sessionsDir, mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            viewModel.deleteSession(active.absolutePath)
            advanceUntilIdle()

            assertTrue(active.exists())
            assertTrue(
                viewModel.state.value.error.orEmpty().contains("Cannot delete the active session"),
            )
        }

    @Test
    fun exportHtmlStoresExportedPath() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            backend.responses["export_html"] = """{"path":"/tmp/session.html"}"""
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            viewModel.exportHtml()
            advanceUntilIdle()

            assertEquals("/tmp/session.html", viewModel.state.value.exportedHtmlPath)
            assertTrue(viewModel.state.value.status.orEmpty().contains("Exported to session.html"))
        }

    @Test
    fun switchingSessionsInvalidatesExportedHtml() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val sessionsDir = temp.newFolder("sessions")
            val pathA = File(sessionsDir, "a.jsonl").absolutePath
            val pathB = File(sessionsDir, "b.jsonl").absolutePath
            backend.stateResult = buildJsonObject {
                put("isStreaming", false)
                put("sessionId", "a")
                put("sessionFile", pathA)
            }.toString()
            backend.responses["export_html"] = """{"path":"/tmp/a.html"}"""
            val viewModel = createViewModel(backend, sessionsDir, mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            viewModel.exportHtml()
            advanceUntilIdle()
            assertEquals(pathA, viewModel.state.value.exportedHtmlSessionPath)

            backend.stateResult = buildJsonObject {
                put("isStreaming", false)
                put("sessionId", "b")
                put("sessionFile", pathB)
            }.toString()
            viewModel.switchSession(pathB)
            advanceUntilIdle()

            assertEquals(pathB, viewModel.state.value.sessionFile)
            assertEquals(null, viewModel.state.value.exportedHtmlPath)
            assertEquals(null, viewModel.state.value.exportedHtmlSessionPath)
            assertFalse(
                exportDependsOnSession(
                    viewModel.state.value.exportedHtmlSessionPath,
                    viewModel.state.value.sessionFile.orEmpty(),
                ),
            )
        }

    @Test
    fun handoffInvalidatesExportedHtml() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            backend.stateResult = """{"isStreaming":false,"sessionFile":"/sessions/a.jsonl"}"""
            backend.responses["export_html"] = """{"path":"/tmp/a.html"}"""
            backend.responses["handoff"] = """{"savedPath":"/sessions/b.jsonl"}"""
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            viewModel.exportHtml()
            advanceUntilIdle()
            assertEquals("/tmp/a.html", viewModel.state.value.exportedHtmlPath)

            viewModel.handoff()
            advanceUntilIdle()

            assertEquals(null, viewModel.state.value.exportedHtmlPath)
            assertEquals(null, viewModel.state.value.exportedHtmlSessionPath)
        }

    @Test
    fun lateExportResponseAfterSwitchIsDropped() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val sessionsDir = temp.newFolder("sessions")
            val pathA = File(sessionsDir, "a.jsonl").absolutePath
            val pathB = File(sessionsDir, "b.jsonl").absolutePath
            backend.stateResult = buildJsonObject {
                put("isStreaming", false)
                put("sessionId", "a")
                put("sessionFile", pathA)
            }.toString()
            backend.responses["export_html"] = """{"path":"/tmp/a.html"}"""
            val viewModel = createViewModel(backend, sessionsDir, mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            backend.holdType = "export_html"
            viewModel.exportHtml()
            runCurrent()

            backend.stateResult = buildJsonObject {
                put("isStreaming", false)
                put("sessionId", "b")
                put("sessionFile", pathB)
            }.toString()
            viewModel.switchSession(pathB)
            repeat(5) { runCurrent() }
            assertEquals(pathB, viewModel.state.value.sessionFile)

            backend.releaseHeld()
            runCurrent()
            advanceUntilIdle()

            assertEquals(null, viewModel.state.value.exportedHtmlPath)
            assertEquals(null, viewModel.state.value.exportedHtmlSessionPath)
        }

    @Test
    fun deleteClearsExportOwnedByDeletedSession() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val sessionsDir = temp.newFolder("sessions")
            val exportedSession = File(sessionsDir, "a.jsonl").apply { writeText("{}") }
            val activeSession = File(sessionsDir, "b.jsonl").apply { writeText("{}") }
            backend.stateResult = buildJsonObject {
                put("isStreaming", false)
                put("sessionId", "b")
                put("sessionFile", activeSession.absolutePath)
            }.toString()
            backend.deleteSessionResult = """{"ok":true}"""
            val viewModel = createViewModel(backend, sessionsDir, mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            // White-box seed: normal switch flows now clear exports, so seed a stale one
            // to exercise the canonical delete comparison.
            val stateFlow = mutableStateFlow(viewModel)
            stateFlow.value = stateFlow.value.copy(
                exportedHtmlPath = "/tmp/a.html",
                exportedHtmlSessionPath = exportedSession.absolutePath,
            )

            viewModel.deleteSession(exportedSession.absolutePath)
            advanceUntilIdle()

            assertEquals(null, viewModel.state.value.exportedHtmlPath)
            assertEquals(null, viewModel.state.value.exportedHtmlSessionPath)
        }

    @Test
    fun loadStatsParsesContextThinkingAndMessageCount() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            backend.responses["get_session_stats"] = """
                {
                  "totalMessages": 42,
                  "thinkingLevel": "high",
                  "autoCompactionEnabled": true,
                  "contextUsage": {"tokens": 1234, "contextWindow": 200000}
                }
            """.trimIndent()
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            val state = viewModel.state.value
            assertEquals(42, state.messageCount)
            assertEquals("high", state.thinkingLevel)
            assertEquals(1234L, state.contextTokens)
            assertEquals(200000L, state.contextWindow)
            assertTrue(state.autoCompaction)
        }

    @Test
    fun loadSessionsMergesDurableSessionsAndDeletesInactiveVirtualPath() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val sessionsDir = temp.newFolder("sessions")
            val virtualInactive = File(sessionsDir, "durable-1.jsonl")
            val virtualActive = File(sessionsDir, "durable-active.jsonl")
            backend.stateResult = buildJsonObject {
                put("isStreaming", false)
                put("sessionId", "durable-active")
                put("sessionFile", virtualActive.absolutePath)
            }.toString()
            backend.listSessionsResult = buildJsonObject {
                put("ok", true)
                put(
                    "sessions",
                    kotlinx.serialization.json.buildJsonArray {
                        add(
                            buildJsonObject {
                                put("id", "durable-1")
                                put("title", "Feature work")
                                put("modifiedMs", 2000L)
                                put("sizeBytes", 4096L)
                                put("path", virtualInactive.absolutePath)
                            },
                        )
                        add(
                            buildJsonObject {
                                put("id", "durable-active")
                                put("title", "Current")
                                put("modifiedMs", 3000L)
                                put("sizeBytes", 4096L)
                                put("path", virtualActive.absolutePath)
                            },
                        )
                    },
                )
            }.toString()
            backend.deleteSessionResult = """{"ok":true}"""

            val viewModel = createViewModel(backend, sessionsDir, mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            assertEquals(2, viewModel.state.value.sessions.size)
            assertEquals("Feature work", viewModel.state.value.sessions[1].name)

            viewModel.deleteSession(virtualActive.absolutePath)
            advanceUntilIdle()
            assertTrue(backend.deletedIds.isEmpty())

            viewModel.deleteSession(virtualInactive.absolutePath)
            advanceUntilIdle()
            assertEquals(listOf("durable-1"), backend.deletedIds)
            assertEquals(1, viewModel.state.value.sessions.size)
        }

    @Test
    fun loadBranchPointsParsesEntryIdsTextAndRole() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            backend.responses["get_branch_messages"] = """
                {"messages":[
                  {"entryId":"entry-1","text":"first","role":"user"},
                  {"entryId":"entry-2","text":"second"}
                ]}
            """.trimIndent()
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            val state = viewModel.state.value
            assertEquals(listOf("entry-1", "entry-2"), state.branchPoints.map { it.entryId })
            assertEquals("first", state.branchPoints[0].text)
            assertEquals("user", state.branchPoints[1].role)
            assertFalse(state.loadingBranchPoints)
            assertTrue(backend.sent.any { it.contains("\"get_branch_messages\"") })
        }

    @Test
    fun branchFromSendsEntryIdReloadsBranchPointsAndIgnoresBlank() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            backend.responses["get_branch_messages"] = """{"messages":[{"entryId":"entry-1","text":"one"}]}"""
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()
            assertEquals(listOf("entry-1"), viewModel.state.value.branchPoints.map { it.entryId })

            backend.responses["get_branch_messages"] = """{"messages":[{"entryId":"entry-2","text":"two"}]}"""
            viewModel.branchFrom("  entry-1  ")
            advanceUntilIdle()

            val command = backend.sent.last { it.contains("\"type\":\"branch\"") }
            assertTrue(command.contains("\"entryId\":\"entry-1\""))
            assertEquals("Branched at entry-1", viewModel.state.value.status)
            assertEquals(listOf("entry-2"), viewModel.state.value.branchPoints.map { it.entryId })

            val sentBeforeBlank = backend.sent.size
            viewModel.branchFrom("   ")
            advanceUntilIdle()
            assertEquals(sentBeforeBlank, backend.sent.size)
        }

    @Test
    fun loadBranchPointsFailureClearsStalePointsAndReportsError() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            backend.responses["get_branch_messages"] = """{"messages":[{"entryId":"entry-1","text":"one"}]}"""
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()
            assertEquals(listOf("entry-1"), viewModel.state.value.branchPoints.map { it.entryId })

            backend.failures["get_branch_messages"] = "branch scope unavailable"
            viewModel.loadBranchPoints()
            advanceUntilIdle()

            val state = viewModel.state.value
            assertTrue(state.branchPoints.isEmpty())
            assertFalse(state.loadingBranchPoints)
            assertTrue(state.error.orEmpty().contains("branch scope unavailable"))
        }

    @Test
    fun agentEndFrameReloadsBranchPoints() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            backend.responses["get_branch_messages"] = """{"messages":[{"entryId":"entry-1","text":"one"}]}"""
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            backend.responses["get_branch_messages"] = """
                {"messages":[
                  {"entryId":"entry-1","text":"one"},
                  {"entryId":"entry-2","text":"two"}
                ]}
            """.trimIndent()
            backend.frames.emit("""{"type":"agent_end"}""")
            advanceUntilIdle()

            assertEquals(
                listOf("entry-1", "entry-2"),
                viewModel.state.value.branchPoints.map { it.entryId },
            )
            assertFalse(viewModel.state.value.streaming)
        }

    @Test
    fun getStateParsesFastModeEnabled() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            backend.stateResult = """{"isStreaming":false,"fastModeEnabled":true}"""
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            assertTrue(viewModel.state.value.fastModeEnabled)
        }

    @Test
    fun readyFrameReloadsDurableSessionsAfterInitialUnboundError() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val sessionsDir = temp.newFolder("sessions")
            backend.listSessionsResult = """{"ok":false,"error":"agent service not bound"}"""

            val viewModel = createViewModel(backend, sessionsDir, mainDispatcherRule.dispatcher)
            advanceUntilIdle()
            assertTrue(viewModel.state.value.sessions.isEmpty())

            backend.listSessionsResult = buildJsonObject {
                put("ok", true)
                put(
                    "sessions",
                    kotlinx.serialization.json.buildJsonArray {
                        add(
                            buildJsonObject {
                                put("id", "durable-after-ready")
                                put("title", "Loaded on ready")
                                put("modifiedMs", 5000L)
                                put("sizeBytes", 0L)
                                put("path", File(sessionsDir, "durable-after-ready.jsonl").absolutePath)
                            },
                        )
                    },
                )
            }.toString()

            backend.frames.emit("""{"type":"ready"}""")
            advanceUntilIdle()

            assertEquals(1, viewModel.state.value.sessions.size)
            assertEquals("Loaded on ready", viewModel.state.value.sessions.single().name)
        }

    @Test
    fun loadSessionsParsesWorkspaceCwd() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val sessionsDir = temp.newFolder("sessions")
            backend.listSessionsResult = buildJsonObject {
                put("ok", true)
                put(
                    "sessions",
                    kotlinx.serialization.json.buildJsonArray {
                        add(
                            buildJsonObject {
                                put("id", "proj-1")
                                put("title", "Workspace session")
                                put("cwd", "/sdcard/Projects/demo")
                                put("modifiedMs", 6000L)
                                put("sizeBytes", 1024L)
                                put("path", File(sessionsDir, "proj-1.jsonl").absolutePath)
                            },
                        )
                    },
                )
            }.toString()

            val viewModel = createViewModel(backend, sessionsDir, mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            assertEquals("/sdcard/Projects/demo", viewModel.state.value.sessions.single().cwd)
        }
    @Test
    fun workspaceFilterMatchesCanonicalCwdAndToggles() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val sessionsDir = temp.newFolder("sessions")
            val projectA = temp.newFolder("project-a")
            val projectB = temp.newFolder("project-b")
            val relativeA = File(projectA, "../project-a").path
            backend.listSessionsResult = buildJsonObject {
                put("ok", true)
                put(
                    "sessions",
                    kotlinx.serialization.json.buildJsonArray {
                        add(
                            buildJsonObject {
                                put("id", "a1")
                                put("title", "Project A session")
                                put("cwd", relativeA)
                                put("modifiedMs", 7000L)
                                put("sizeBytes", 512L)
                                put("path", File(sessionsDir, "a1.jsonl").absolutePath)
                            },
                        )
                        add(
                            buildJsonObject {
                                put("id", "b1")
                                put("title", "Project B session")
                                put("cwd", projectB.absolutePath)
                                put("modifiedMs", 6000L)
                                put("sizeBytes", 512L)
                                put("path", File(sessionsDir, "b1.jsonl").absolutePath)
                            },
                        )
                    },
                )
            }.toString()

            val viewModel = createViewModel(backend, sessionsDir, mainDispatcherRule.dispatcher)
            viewModel.setActiveWorkspacePath(projectA.absolutePath)
            advanceUntilIdle()

            assertEquals(2, viewModel.state.value.visibleSessions.size)
            viewModel.setFilterByWorkspace(true)
            assertEquals(listOf("Project A session"), viewModel.state.value.visibleSessions.map { it.name })
            viewModel.setFilterByWorkspace(false)
            assertEquals(2, viewModel.state.value.visibleSessions.size)
        }

    @Test
    fun forkSessionSendsForkCommandAndActivatesForkCwd() =
        runTest(mainDispatcherRule.dispatcher) {
            val sessionsDir = temp.newFolder("sessions")
            val backend = FakeBackend()
            val forkedPath = File(sessionsDir, "forked.jsonl").absolutePath
            backend.responses["fork"] =
                """{"path":"$forkedPath","sessionId":"forked","cwd":"/tmp/project"}"""
            backend.responses["switch_session"] =
                """{"cwd":"/tmp/project","sessionFile":"$forkedPath"}"""
            val viewModel = createViewModel(backend, sessionsDir, mainDispatcherRule.dispatcher)
            advanceUntilIdle()
            var activated: String? = null
            viewModel.onSessionActivated = { activated = it }

            viewModel.forkSession("/sessions/source.jsonl")
            advanceUntilIdle()

            val types = backend.sent.mapNotNull { command ->
                (Json.parseToJsonElement(command) as? JsonObject)
                    ?.get("type")?.jsonPrimitive?.contentOrNull
            }
            assertTrue("fork" in types)
            assertTrue(
                backend.sent.any {
                    it.contains("\"type\":\"fork\"") &&
                        it.contains("\"sessionPath\":\"/sessions/source.jsonl\"")
                },
            )
            assertEquals("/tmp/project", activated)
            assertEquals(null, viewModel.state.value.error)
        }

    @Test
    fun switchSessionClearsErrorAndActivatesCwd() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()
            var activated: String? = null
            viewModel.onSessionActivated = { activated = it }

            backend.failures["switch_session"] = "boom"
            viewModel.switchSession("/sessions/old.jsonl")
            advanceUntilIdle()
            assertTrue(viewModel.state.value.error?.contains("boom") == true)

            backend.failures.clear()
            backend.responses["switch_session"] = """{"cwd":"/tmp/next-project"}"""
            viewModel.switchSession("/sessions/new.jsonl")
            advanceUntilIdle()

            assertEquals(null, viewModel.state.value.error)
            assertEquals("/tmp/next-project", activated)
        }

    @Test
    fun readyFrameClearsPreviousError() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            backend.failures["switch_session"] = "boom"
            viewModel.switchSession("/sessions/old.jsonl")
            advanceUntilIdle()
            assertTrue(viewModel.state.value.error?.contains("boom") == true)

            backend.frames.emit("""{"type":"ready"}""")
            advanceUntilIdle()

            assertEquals(null, viewModel.state.value.error)
        }

    @Test
    fun loadSessionsFlagsLoadingUntilScanCompletes() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val viewModel = createViewModel(backend, temp.newFolder("sessions"), mainDispatcherRule.dispatcher)
            advanceUntilIdle()
            assertFalse(viewModel.state.value.loadingSessions)

            viewModel.loadSessions()
            assertTrue(viewModel.state.value.loadingSessions)

            advanceUntilIdle()
            assertFalse(viewModel.state.value.loadingSessions)
        }

    @Test
    fun unrelatedUpdatesReuseMemoisedVisibleSessions() =
        runTest(mainDispatcherRule.dispatcher) {
            val backend = FakeBackend()
            val sessionsDir = temp.newFolder("sessions")
            backend.listSessionsResult = buildJsonObject {
                put("ok", true)
                put(
                    "sessions",
                    kotlinx.serialization.json.buildJsonArray {
                        add(
                            buildJsonObject {
                                put("id", "memo-1")
                                put("title", "Memo session")
                                put("modifiedMs", 1000L)
                                put("sizeBytes", 0L)
                                put("path", File(sessionsDir, "memo-1.jsonl").absolutePath)
                            },
                        )
                    },
                )
            }.toString()
            val viewModel = createViewModel(backend, sessionsDir, mainDispatcherRule.dispatcher)
            advanceUntilIdle()

            val visible = viewModel.state.value.visibleSessions
            assertEquals(1, visible.size)

            viewModel.dismissError()
            viewModel.dismissStatus()

            assertSame(visible, viewModel.state.value.visibleSessions)
        }
}
