package dev.aragent.feature.sessions

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.rpc.AgentRepository
import dev.aragent.core.data.rpc.RpcCommand
import dev.aragent.core.data.rpc.RpcFrame
import dev.aragent.core.data.rpc.RpcFrameTypes
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull
import java.io.File

data class SessionEntry(
    val name: String,
    val path: String,
    val modified: Long,
    val sizeKb: Long = 0L,
    val sessionName: String? = null,
    val cwd: String? = null,
    val canonicalCwd: String? = null,
    val corrupt: Boolean = false,
)

/** One user message on the active branch (`get_branch_messages`). */
data class BranchPoint(
    val entryId: String,
    val text: String,
    val role: String = "user",
)

/** `get_advisor_status` view: rendered status text, or `configured=false`. */
data class AdvisorInfo(
    val configured: Boolean = false,
    val status: String? = null,
)

data class SessionStatsUi(
    val thinkingLevel: String? = null,
    val contextTokens: Long = 0L,
    val contextWindow: Long = 0L,
    val messageCount: Int = 0,
    val autoCompaction: Boolean = false,
)

data class ModelOption(
    val provider: String,
    val modelId: String,
) {
    val label: String get() = "$provider/$modelId"
}

data class SessionsUiState(
    val sessionId: String? = null,
    val sessionName: String? = null,
    val sessionFile: String? = null,
    val currentModel: String? = null,
    val streaming: Boolean = false,
    val models: List<ModelOption> = emptyList(),
    val sessions: List<SessionEntry> = emptyList(),
    val loadingSessions: Boolean = false,
    /** Memoised filter/sort result; maintained by [SessionsViewModel] when its inputs change. */
    val visibleSessions: List<SessionEntry> = emptyList(),
    val selectedSessionPath: String? = null,
    val stats: SessionStatsUi = SessionStatsUi(),
    val branchPoints: List<BranchPoint> = emptyList(),
    val loadingBranchPoints: Boolean = false,
    val fastModeEnabled: Boolean = false,
    val advisorInfo: AdvisorInfo = AdvisorInfo(),
    val exportedHtmlPath: String? = null,
    val exportedHtmlSessionPath: String? = null,
    val activeWorkspaceCanonicalPath: String? = null,
    val filterByWorkspace: Boolean = false,
    val searchQuery: String = "",
    val pinnedPaths: Set<String> = emptySet(),
    val exportingZip: Boolean = false,
    val status: String? = null,
    val error: String? = null,
) {
    val thinkingLevel: String? get() = stats.thinkingLevel
    val contextTokens: Long get() = stats.contextTokens
    val contextWindow: Long get() = stats.contextWindow
    val messageCount: Int get() = stats.messageCount
    val autoCompaction: Boolean get() = stats.autoCompaction
}

class SessionsViewModel(
    private val repository: AgentRepository,
    private val sessionsDir: File,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) : ViewModel() {

    private val _state = MutableStateFlow(SessionsUiState())
    val state: StateFlow<SessionsUiState> = _state.asStateFlow()

    /**
     * Single write path. Recomputes [SessionsUiState.visibleSessions] only when one of
     * its inputs changes, so screens never filter or sort during recomposition.
     */
    private fun updateState(transform: (SessionsUiState) -> SessionsUiState) {
        _state.update { current ->
            val next = transform(current)
            val viewInputsChanged =
                next.sessions !== current.sessions ||
                    next.filterByWorkspace != current.filterByWorkspace ||
                    next.activeWorkspaceCanonicalPath != current.activeWorkspaceCanonicalPath ||
                    next.searchQuery != current.searchQuery ||
                    next.pinnedPaths != current.pinnedPaths
            if (viewInputsChanged) {
                next.copy(
                    visibleSessions = filterVisibleSessions(
                        sessions = next.sessions,
                        filterByWorkspace = next.filterByWorkspace,
                        activeWorkspaceCanonicalPath = next.activeWorkspaceCanonicalPath,
                        searchQuery = next.searchQuery,
                        pinnedPaths = next.pinnedPaths,
                    ),
                )
            } else {
                next
            }
        }
    }

    /**
     * Invoked after a session switch/fork commits. The host resolves `cwd` to
     * the active workspace, refreshes chat, and navigates to the transcript.
     */
    var onSessionActivated: ((String?) -> Unit)? = null

    init {
        viewModelScope.launch { repository.frames.collect(::handleFrame) }
        refresh()
        loadModels()
        loadStats()
    }

    fun setSearchQuery(query: String) {
        updateState { it.copy(searchQuery = query) }
    }

    fun togglePin(path: String) {
        if (path.isBlank()) return
        updateState {
            val pinned = if (path in it.pinnedPaths) {
                it.pinnedPaths - path
            } else {
                it.pinnedPaths + path
            }
            it.copy(pinnedPaths = pinned)
        }
    }

    fun moveActiveSession(targetCwd: String) {
        val target = targetCwd.trim()
        if (target.isEmpty()) return
        val sessionId = _state.value.sessionId
        if (sessionId.isNullOrBlank()) {
            updateState { it.copy(error = "No active session to move") }
            return
        }
        viewModelScope.launch {
            repository.moveSession(sessionsDir.absolutePath, sessionId, target)
                .onSuccess {
                    updateState { it.copy(status = "Session moved to $target", error = null) }
                    refresh()
                }
                .onFailure { error ->
                    updateState { it.copy(error = error.message ?: "Unable to move session") }
                }
        }
    }

    /**
     * Exports the active session into a unique temp archive and invokes
     * [writeToDestination] on the IO dispatcher. The temp archive is deleted only
     * when the sink completes; otherwise its path is reported so the user can
     * recover it. The whole sequence is owned by `viewModelScope`, so it survives
     * screen recreation and navigation.
     */
    fun exportZip(writeToDestination: suspend (File) -> Unit) {
        if (_state.value.exportingZip) return
        val sessionId = _state.value.sessionId
        if (sessionId.isNullOrBlank()) {
            updateState { it.copy(error = "No active session to export") }
            return
        }
        updateState { it.copy(exportingZip = true, error = null) }
        viewModelScope.launch(ioDispatcher) {
            val tempFile = runCatching {
                File.createTempFile("aragent-session-", ".zip")
            }.getOrElse { error ->
                updateState {
                    it.copy(
                        exportingZip = false,
                        error = "Unable to create zip temp file: ${error.message ?: "unknown error"}",
                    )
                }
                return@launch
            }
            try {
                val exported = repository.exportSessionZip(
                    sessionsDir.absolutePath,
                    sessionId,
                    tempFile.absolutePath,
                )
                if (exported.isFailure) {
                    tempFile.delete()
                    updateState {
                        it.copy(
                            status = null,
                            error = exported.exceptionOrNull()?.message
                                ?: "Unable to export session zip",
                        )
                    }
                    return@launch
                }
                try {
                    writeToDestination(tempFile)
                    tempFile.delete()
                    updateState { it.copy(status = "Saved session zip", error = null) }
                } catch (cancelled: kotlinx.coroutines.CancellationException) {
                    throw cancelled
                } catch (error: Throwable) {
                    updateState {
                        it.copy(
                            status = null,
                            error = "Unable to save zip (${error.message ?: "copy failed"}); " +
                                "temp: ${tempFile.absolutePath}",
                        )
                    }
                }
            } finally {
                updateState { it.copy(exportingZip = false) }
            }
        }
    }

    fun setActiveWorkspacePath(path: String?) {
        viewModelScope.launch {
            val canonical = withContext(ioDispatcher) {
                path?.trim()?.takeIf { it.isNotEmpty() }?.let { raw ->
                    runCatching { File(raw).canonicalPath }.getOrElse { raw }
                }
            }
            updateState { it.copy(activeWorkspaceCanonicalPath = canonical) }
        }
    }

    fun setFilterByWorkspace(enabled: Boolean) {
        updateState { it.copy(filterByWorkspace = enabled) }
    }

    fun loadSessions() {
        updateState { it.copy(loadingSessions = true) }
        viewModelScope.launch {
            try {
                val nativeEntries = withContext(ioDispatcher) {
                    repository.listSessions(sessionsDir.absolutePath)
                        .getOrNull()
                        ?.let(::parseNativeSessions)
                        .orEmpty()
                }
                val legacyEntries = withContext(ioDispatcher) { scanLegacyJsonlSessions() }
                val merged = withContext(ioDispatcher) {
                    (nativeEntries + legacyEntries)
                        .distinctBy { entry ->
                            runCatching { File(entry.path).canonicalPath }.getOrElse { entry.path }
                        }
                        .sortedByDescending { it.modified }
                        .take(MAX_SESSIONS)
                }
                updateState { it.copy(sessions = merged) }
            } finally {
                updateState { it.copy(loadingSessions = false) }
            }
        }
    }

    private fun parseNativeSessions(element: JsonElement): List<SessionEntry> {
        val array = (element as? JsonObject)?.get("sessions") as? JsonArray ?: return emptyList()
        return array.mapNotNull { item ->
            val obj = item as? JsonObject ?: return@mapNotNull null
            val id = obj["id"].asStringOrNull()?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            val title = obj["title"].asStringOrNull()?.takeIf { it.isNotBlank() }
            val path = obj["path"].asStringOrNull()?.takeIf { it.isNotBlank() }
                ?: File(sessionsDir, "$id.jsonl").absolutePath
            val modified = obj["modifiedMs"].asLongOrNull() ?: 0L
            val sizeBytes = obj["sizeBytes"].asLongOrNull() ?: 0L
            val cwd = obj["cwd"].asStringOrNull()?.takeIf { it.isNotBlank() }
            val canonicalCwd = cwd?.let { raw -> runCatching { File(raw).canonicalPath }.getOrElse { raw } }
            SessionEntry(
                name = title ?: formatSessionTitle("$id.jsonl"),
                path = path,
                modified = modified,
                sizeKb = sizeBytes / 1024L,
                sessionName = title,
                cwd = cwd,
                canonicalCwd = canonicalCwd,
                corrupt = obj["corrupt"].asBooleanOrNull() == true,
            )
        }
    }

    private fun scanLegacyJsonlSessions(): List<SessionEntry> = runCatching {
        sessionsDir.listFiles()
            ?.asSequence()
            ?.filter { it.isFile && it.name.endsWith(".jsonl") }
            ?.sortedByDescending { it.lastModified() }
            ?.take(MAX_SESSIONS)
            ?.map { file ->
                val headerName = readSessionHeaderName(file)
                SessionEntry(
                    name = headerName ?: formatSessionTitle(file.name),
                    path = file.absolutePath,
                    modified = file.lastModified(),
                    sizeKb = file.length() / 1024L,
                    sessionName = headerName,
                )
            }
            ?.toList()
            .orEmpty()
    }.getOrDefault(emptyList())
    fun selectSession(path: String) {
        updateState { it.copy(selectedSessionPath = path) }
    }

    fun resumeSelectedSession() {
        val path = _state.value.selectedSessionPath ?: return
        switchSession(path)
    }

    fun forkSession(path: String) {
        val target = path.trim()
        if (target.isEmpty()) return
        viewModelScope.launch { forkInto(target) }
    }

    fun forkActiveSession() {
        val path = _state.value.sessionFile ?: _state.value.selectedSessionPath ?: return
        forkSession(path)
    }

    fun forkSelectedSession() {
        val path = _state.value.selectedSessionPath ?: _state.value.sessionFile ?: return
        forkSession(path)
    }

    private suspend fun forkInto(path: String) {
        val result = repository.fork(sessionPath = path)
        val frame = result.getOrNull()
        if (frame == null) {
            fail(result.exceptionOrNull() ?: IllegalStateException("fork failed"))
            return
        }
        val forkedPath = forkedSessionPath(frame.data)
        val cwd = sessionCwd(path, frame.data)
        updateState {
            it.copy(
                status = "Forked session",
                selectedSessionPath = forkedPath ?: it.selectedSessionPath,
                sessionFile = forkedPath ?: it.sessionFile,
                branchPoints = emptyList(),
                exportedHtmlPath = null,
                exportedHtmlSessionPath = null,
                error = null,
            )
        }
        refresh()
        loadSessions()
        if (forkedPath != null && forkedPath != path) {
            activateSession(forkedPath, requestedCwd = cwd)
        } else {
            onSessionActivated?.invoke(cwd)
        }
    }

    /** Path of the newly created fork, from the RPC payload when present. */
    private fun forkedSessionPath(data: JsonElement?): String? {
        data.asStringOrNull()?.takeIf { it.isNotBlank() }?.let { return it }
        val obj = data as? JsonObject ?: return null
        val explicit = obj["savedPath"].asStringOrNull()
            ?: obj["sessionFile"].asStringOrNull()
            ?: obj["path"].asStringOrNull()
            ?: obj["forkedPath"].asStringOrNull()
        if (!explicit.isNullOrBlank()) return explicit
        val id = obj["id"].asStringOrNull() ?: obj["sessionId"].asStringOrNull()
        return id?.takeIf { it.isNotBlank() }?.let { File(sessionsDir, "$it.jsonl").absolutePath }
    }

    fun refresh() {
        loadSessions()
        loadBranchPoints()
        viewModelScope.launch {
            repository.state()
                .onSuccess(::applyState)
                .onFailure { error ->
                    updateState { it.copy(error = error.message ?: "state unavailable") }
                }
        }
    }

    fun loadModels() {
        AragentLog.i(AragentLog.TAG_UI, "SessionsViewModel.loadModels")
        viewModelScope.launch {
            repository.send(RpcCommand.GetAvailableModels())
                .onFailure { error ->
                    AragentLog.w(AragentLog.TAG_UI, "SessionsViewModel.loadModels failed", error)
                    updateState { it.copy(error = error.message ?: "models unavailable") }
                }
        }
    }

    fun newSession() {
        AragentLog.i(AragentLog.TAG_UI, "SessionsViewModel.newSession")
        viewModelScope.launch {
            repository.send(RpcCommand.NewSession())
                .onSuccess {
                    updateState {
                        it.copy(
                            status = "New session created",
                            selectedSessionPath = null,
                            branchPoints = emptyList(),
                            exportedHtmlPath = null,
                            exportedHtmlSessionPath = null,
                        )
                    }
                    refresh()
                    loadSessions()
                }
                .onFailure(::fail)
        }
    }

    fun switchSession(sessionPath: String) {
        val path = sessionPath.trim()
        if (path.isEmpty()) return
        AragentLog.i(AragentLog.TAG_UI, "SessionsViewModel.switchSession path=${File(path).name}")
        viewModelScope.launch {
            activateSession(path, requestedCwd = null)
        }
    }

    /**
     * Sends `switch_session` and waits for the runtime's response before the
     * UI claims success. The cwd is resolved from the response or the scanned
     * session entry, then handed to [onSessionActivated].
     */
    private suspend fun activateSession(path: String, requestedCwd: String?) {
        repository.request(timeoutMs = SWITCH_TIMEOUT_MS) { id ->
            RpcCommand.SwitchSession(id = id, sessionPath = path)
        }.onSuccess { frame ->
            val cwd = requestedCwd
                ?: sessionCwd(path, frame.data)
            updateState {
                it.copy(
                    status = "Session switched",
                    selectedSessionPath = path,
                    sessionFile = path,
                    branchPoints = emptyList(),
                    loadingBranchPoints = false,
                    exportedHtmlPath = null,
                    exportedHtmlSessionPath = null,
                    error = null,
                )
            }
            refresh()
            onSessionActivated?.invoke(cwd)
        }.onFailure(::fail)
    }

    private fun sessionCwd(path: String, data: JsonElement?): String? =
        (data as? JsonObject)?.get("cwd").asStringOrNull()
            ?: _state.value.sessions.firstOrNull { it.path == path }?.cwd

    fun setModel(provider: String, modelId: String) {
        if (provider.isBlank() || modelId.isBlank()) return
        AragentLog.i(AragentLog.TAG_UI, "SessionsViewModel.setModel $provider/$modelId")
        viewModelScope.launch {
            repository.request(timeoutMs = MODEL_TIMEOUT_MS) { id ->
                RpcCommand.SetModel(id = id, provider = provider, modelId = modelId)
            }
                .onSuccess {
                    updateState { it.copy(status = "Model set to $provider/$modelId") }
                    refresh()
                }
                .onFailure(::fail)
        }
    }

    fun loadBranchPoints() {
        viewModelScope.launch {
            updateState { it.copy(loadingBranchPoints = true) }
            repository.request(timeoutMs = 15_000L) { id ->
                RpcCommand.GetBranchMessages(id = id)
            }.onSuccess { frame ->
                updateState {
                    it.copy(
                        branchPoints = parseBranchPoints(frame.data),
                        loadingBranchPoints = false,
                    )
                }
            }.onFailure { error ->
                updateState {
                    it.copy(
                        branchPoints = emptyList(),
                        loadingBranchPoints = false,
                        error = error.message ?: "branch points unavailable",
                    )
                }
            }
        }
    }

    fun branchFrom(entryId: String) {
        val id = entryId.trim()
        if (id.isEmpty()) return
        viewModelScope.launch {
            repository.send(RpcCommand.Branch(entryId = id))
                .onSuccess {
                    updateState { it.copy(status = "Branched at $id") }
                    loadBranchPoints()
                }
                .onFailure(::fail)
        }
    }

    /** Kept for `AppNavHost`'s `sessionsVm::branch` method reference. */
    fun branch(entryId: String) = branchFrom(entryId)

    fun renameSession(name: String) {
        val trimmed = name.trim()
        if (trimmed.isEmpty()) return
        viewModelScope.launch {
            repository.request { id ->
                RpcCommand.SetSessionName(id = id, name = trimmed)
            }.onSuccess {
                updateState { it.copy(sessionName = trimmed, status = "Session renamed") }
                loadSessions()
            }.onFailure(::fail)
        }
    }

    fun deleteSession(path: String) {
        val trimmed = path.trim()
        if (trimmed.isEmpty()) return
        viewModelScope.launch {
            val liveState = repository.state().getOrNull() as? JsonObject
            val activePath = (liveState?.get("sessionFile").asStringOrNull() ?: _state.value.sessionFile)
                ?.let { active -> runCatching { File(active).canonicalPath }.getOrNull() }
            val activeId = liveState?.get("sessionId").asStringOrNull() ?: _state.value.sessionId
            val exportedOwnerSnapshot = _state.value.exportedHtmlSessionPath
            val validated = withContext(ioDispatcher) {
                runCatching {
                    val file = File(trimmed).canonicalFile
                    val dir = sessionsDir.canonicalFile
                    require(file.parentFile == dir && file.name.endsWith(".jsonl")) {
                        "Not a session file"
                    }
                    val sessionId = file.name.removeSuffix(".jsonl")
                    require(sessionId.isNotBlank()) { "Not a session file" }
                    check(activePath != file.canonicalPath && activeId != sessionId) {
                        "Cannot delete the active session"
                    }
                    val exportedOwnerCanonical = exportedOwnerSnapshot
                        ?.let { owner -> runCatching { File(owner).canonicalPath }.getOrNull() }
                    Triple(
                        file,
                        sessionId,
                        exportDependsOnSession(exportedOwnerCanonical, file.canonicalPath),
                    )
                }
            }
            val (file, sessionId, exportedAffected) = validated.getOrElse { error ->
                fail(error)
                return@launch
            }
            val nativeDelete = repository.deleteSession(sessionsDir.absolutePath, sessionId)
            val deleted = if (nativeDelete.isSuccess) {
                Result.success(file)
            } else {
                val msg = nativeDelete.exceptionOrNull()?.message.orEmpty()
                if (msg.contains("native delete unavailable") && file.isFile) {
                    withContext(ioDispatcher) {
                        runCatching {
                            check(file.delete()) { "Could not delete ${file.name}" }
                            file
                        }
                    }
                } else {
                    Result.failure(nativeDelete.exceptionOrNull() ?: IllegalStateException("Could not delete ${file.name}"))
                }
            }
            deleted.onSuccess { target ->
                updateState { current ->
                    current.copy(
                        sessions = current.sessions.filterNot { it.path == trimmed },
                        selectedSessionPath = current.selectedSessionPath?.takeUnless { it == trimmed },
                        status = "Deleted ${target.name}",
                        exportedHtmlPath = if (exportedAffected) null else current.exportedHtmlPath,
                        exportedHtmlSessionPath = if (exportedAffected) {
                            null
                        } else {
                            current.exportedHtmlSessionPath
                        },
                    )
                }
            }.onFailure(::fail)
        }
    }

    fun exportHtml() {
        val exportingSession = _state.value.sessionFile
        viewModelScope.launch {
            repository.request(timeoutMs = EXPORT_TIMEOUT_MS) { id ->
                RpcCommand.ExportHtml(id = id)
            }.onSuccess { frame ->
                val path = (frame.data as? JsonObject)?.get("path").asStringOrNull()
                    ?: frame.data.asStringOrNull()
                updateState { current ->
                    if (!exportResponseStillOwned(current.sessionFile, exportingSession)) {
                        current
                    } else {
                        current.copy(
                            exportedHtmlPath = path,
                            exportedHtmlSessionPath = exportingSession,
                            status = path?.let { exported -> "Exported to ${File(exported).name}" }
                                ?: "Session exported",
                        )
                    }
                }
            }.onFailure(::fail)
        }
    }

    fun loadStats() {
        viewModelScope.launch {
            repository.request { id ->
                RpcCommand.GetSessionStats(id = id)
            }.onSuccess { frame ->
                applyStats(frame.data)
            }.onFailure(::fail)
        }
    }

    fun compactSession() {
        viewModelScope.launch {
            repository.request(timeoutMs = LONG_TIMEOUT_MS) { id ->
                RpcCommand.Compact(id = id)
            }.onSuccess { frame ->
                (frame.data as? JsonObject)?.let { applyStats(it) }
                updateState { it.copy(status = "Session compacted") }
                refresh()
                loadSessions()
                loadStats()
            }.onFailure(::fail)
        }
    }

    fun handoff(instructions: String? = null) {
        val custom = instructions?.trim()?.takeIf { it.isNotEmpty() }
        viewModelScope.launch {
            repository.request(timeoutMs = LONG_TIMEOUT_MS) { id ->
                RpcCommand.Handoff(id = id, customInstructions = custom)
            }.onSuccess { frame ->
                val savedPath = (frame.data as? JsonObject)?.get("savedPath").asStringOrNull()
                updateState {
                    it.copy(
                        status = savedPath?.let { saved -> "Handed off to ${File(saved).name}" }
                            ?: "Handoff complete",
                        exportedHtmlPath = null,
                        exportedHtmlSessionPath = null,
                    )
                }
                refresh()
                loadSessions()
                loadStats()
            }.onFailure(::fail)
        }
    }

    fun dismissError() {
        updateState { it.copy(error = null) }
    }

    private fun handleFrame(frame: RpcFrame) {
        when {
            frame.type == RpcFrameTypes.READY -> {
                updateState { it.copy(error = null) }
                refresh()
                loadModels()
                loadStats()
            }
            frame.type == RpcFrameTypes.AGENT_END -> {
                updateState { it.copy(streaming = false) }
                loadBranchPoints()
                loadStats()
            }
            frame.type == RpcFrameTypes.RESPONSE &&
                frame.command == "get_available_models" &&
                frame.success == true -> {
                val models = parseModels(frame.data)
                updateState { it.copy(models = models) }
            }
            frame.type == RpcFrameTypes.RESPONSE && frame.success == false ->
                fail(IllegalStateException(frame.error ?: "command failed"))
        }
    }

    private fun applyState(element: JsonElement) {
        val objectValue = element as? JsonObject ?: return
        val model = objectValue["model"] as? JsonObject
        val modelLabel = model?.let {
            val provider = it["provider"]?.jsonPrimitive?.contentOrNull
            val id = it["id"]?.jsonPrimitive?.contentOrNull
                ?: it["modelId"]?.jsonPrimitive?.contentOrNull
            if (provider != null && id != null) "$provider/$id" else null
        }
        val nextSessionFile = objectValue["sessionFile"].asStringOrNull()
        updateState {
            val exportStale = exportBelongsToAnotherSession(
                it.exportedHtmlSessionPath,
                nextSessionFile,
            )
            it.copy(
                sessionId = objectValue["sessionId"].asStringOrNull(),
                sessionName = objectValue["sessionName"].asStringOrNull(),
                sessionFile = nextSessionFile,
                currentModel = modelLabel,
                streaming = objectValue["isStreaming"].asBooleanOrNull()
                    ?: (objectValue["isStreaming"].asStringOrNull() == "true"),
                fastModeEnabled = objectValue["fastModeEnabled"].asBooleanOrNull()
                    ?: it.fastModeEnabled,
                stats = statsFrom(objectValue, it.stats),
                exportedHtmlPath = if (exportStale) null else it.exportedHtmlPath,
                exportedHtmlSessionPath = if (exportStale) null else it.exportedHtmlSessionPath,
                error = null,
            )
        }
    }

    private fun statsFrom(source: JsonObject, base: SessionStatsUi): SessionStatsUi {
        val context = source["contextUsage"] as? JsonObject
        return base.copy(
            thinkingLevel = source["thinkingLevel"].asStringOrNull() ?: base.thinkingLevel,
            contextTokens = context?.get("tokens").asLongOrNull() ?: base.contextTokens,
            contextWindow = context?.get("contextWindow").asLongOrNull() ?: base.contextWindow,
            messageCount = source["messageCount"].asIntOrNull()
                ?: source["totalMessages"].asIntOrNull()
                ?: base.messageCount,
            autoCompaction = source["autoCompactionEnabled"].asBooleanOrNull()
                ?: source["autoCompaction"].asBooleanOrNull()
                ?: base.autoCompaction,
        )
    }

    private fun applyStats(element: JsonElement?) {
        val objectValue = element as? JsonObject ?: return
        updateState { it.copy(stats = statsFrom(objectValue, it.stats), error = null) }
    }

    private fun parseBranchPoints(element: JsonElement?): List<BranchPoint> {
        val array = when (element) {
            is JsonArray -> element
            is JsonObject -> element["messages"] as? JsonArray
            else -> null
        } ?: return emptyList()
        return array.mapNotNull { item ->
            val objectValue = item as? JsonObject ?: return@mapNotNull null
            val entryId = objectValue["entryId"].asStringOrNull()?.takeIf { it.isNotBlank() }
                ?: return@mapNotNull null
            BranchPoint(
                entryId = entryId,
                text = objectValue["text"].asStringOrNull().orEmpty(),
                role = objectValue["role"].asStringOrNull()?.takeIf { it.isNotBlank() } ?: "user",
            )
        }
    }

    private fun parseModels(element: JsonElement?): List<ModelOption> {
        val array = when (element) {
            is JsonArray -> element
            is JsonObject -> element["models"] as? JsonArray
            else -> null
        } ?: return emptyList()
        return array.mapNotNull { item ->
            val objectValue = item as? JsonObject ?: return@mapNotNull null
            val provider = objectValue["provider"]?.jsonPrimitive?.contentOrNull
                ?: return@mapNotNull null
            val id = objectValue["id"]?.jsonPrimitive?.contentOrNull
                ?: objectValue["modelId"]?.jsonPrimitive?.contentOrNull
                ?: return@mapNotNull null
            ModelOption(provider = provider, modelId = id)
        }
    }
    fun dismissStatus() {
        updateState { it.copy(status = null) }
    }

    private fun fail(error: Throwable) {
        updateState { it.copy(error = error.message ?: "session command failed") }
    }
    private companion object {
        private fun formatSessionTitle(filename: String): String {
            val stem = filename.removeSuffix(".jsonl")
            val parts = stem.split('_', limit = 2)
            if (parts.size == 2 && parts[0].contains('T')) {
                val compactTime = parts[0].replace('T', ' ').take(16)
                val shortId = parts[1].take(8)
                return "$compactTime · $shortId"
            }
            return stem
        }

        const val MAX_SESSIONS = 200
        const val SWITCH_TIMEOUT_MS = 60_000L
        const val MODEL_TIMEOUT_MS = 15_000L
        const val EXPORT_TIMEOUT_MS = 120_000L
        const val LONG_TIMEOUT_MS = 300_000L
    }
}

/** Reads only the first JSONL header line, capped so a corrupt line cannot exhaust memory. */
private fun readSessionHeaderName(file: File): String? = runCatching {
    val line = file.inputStream().use { stream ->
        val buffer = ByteArray(8192)
        val read = stream.read(buffer)
        if (read <= 0) return@use null
        String(buffer, 0, read, Charsets.UTF_8).substringBefore('\n')
    } ?: return@runCatching null
    val header = Json.parseToJsonElement(line) as? JsonObject ?: return@runCatching null
    (header["title"] ?: header["sessionName"] ?: header["name"])
        .asStringOrNull()
        ?.takeIf { it.isNotBlank() }
}.getOrNull()

private fun JsonElement?.asStringOrNull(): String? =
    (this as? JsonPrimitive)?.contentOrNull

private fun JsonElement?.asLongOrNull(): Long? =
    (this as? JsonPrimitive)?.longOrNull

private fun JsonElement?.asIntOrNull(): Int? =
    (this as? JsonPrimitive)?.intOrNull

private fun JsonElement?.asBooleanOrNull(): Boolean? =
    (this as? JsonPrimitive)?.booleanOrNull
