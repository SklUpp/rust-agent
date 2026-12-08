package dev.aragent.feature.chat

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.rpc.AgentRepository
import dev.aragent.core.data.rpc.ExtensionUiRequest
import dev.aragent.core.data.rpc.ExtensionUiResponse
import dev.aragent.core.data.rpc.RpcCommand
import dev.aragent.core.data.rpc.RpcFrame
import dev.aragent.core.data.rpc.RpcFrameTypes
import dev.aragent.core.data.rpc.RpcImage
import dev.aragent.core.data.rpc.delta
import dev.aragent.core.data.rpc.textContent
import dev.aragent.core.data.rpc.thinkingContent
import kotlinx.coroutines.Job
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.floatOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull

class ChatViewModel(private val repository: AgentRepository) : ViewModel() {

    private val _state = MutableStateFlow(ChatUiState())
    val state: StateFlow<ChatUiState> = _state.asStateFlow()

    private var localEchoSeq = 0
    private var bashSeq = 0
    private var imageSeq = 0
    private var dialogTimeoutJob: Job? = null

    private val builtinCommands = listOf(
        ChatSlashCommand("new", "Start a new session"),
        ChatSlashCommand("compact", "Compress the conversation context"),
        ChatSlashCommand("thinking", "Set thinking level (off, minimal, low, medium, high)"),
        ChatSlashCommand("stats", "Show session statistics"),
        ChatSlashCommand("export", "Export this session as HTML"),
        ChatSlashCommand("handoff", "Hand off this session to a fresh context"),
        ChatSlashCommand("rename", "Rename this session"),
        ChatSlashCommand("help", "List available commands"),
    )

    init {
        viewModelScope.launch { repository.frames.collect(::handleFrame) }
        viewModelScope.launch {
            repository.dialogs.collect { request ->
                showDialog(request)
            }
        }
        refresh()
    }

    fun refresh() {
        viewModelScope.launch {
            repository.messages()
                .onSuccess(::applyMessageSnapshot)
                .onFailure(::fail)
            repository.state()
                .onSuccess(::applyStateSnapshot)
                .onFailure(::fail)
        }
        viewModelScope.launch {
            repository.send(RpcCommand.GetAvailableCommands()).onFailure(::fail)
        }
        viewModelScope.launch {
            repository.send(RpcCommand.GetSubagents()).onFailure(::fail)
        }
    }

    /** Single entry point for the composer: routes `!` bash and `/` commands. */
    fun submit(text: String) {
        sendPrompt(text)
    }

    fun sendPrompt(text: String) {
        val message = text.trim()
        if (message.isEmpty()) return
        when {
            message.startsWith("!") -> {
                runBash(message.removePrefix("!"))
                return
            }
            message.startsWith("/") -> {
                executeSlashCommand(message)
                return
            }
        }
        val selected = _state.value.pendingImages
        val images = selected.toRpcImages()
        val selectedIds = selected.mapTo(HashSet()) { it.id }
        AragentLog.i(
            AragentLog.TAG_UI,
            "ChatViewModel.sendPrompt chars=${message.length} images=${images.size}",
        )
        _state.update { current ->
            current.copy(
                timeline = current.timeline + ChatTimelineItem.Message(
                    ChatMessage(
                        id = "local-${localEchoSeq++}",
                        role = "user",
                        text = message,
                    ),
                ),
                streaming = true,
                error = null,
            )
        }
        viewModelScope.launch {
            repository.send(
                RpcCommand.Prompt(
                    message = message,
                    images = images.ifEmpty { null },
                ),
            ).onSuccess {
                if (selectedIds.isNotEmpty()) {
                    _state.update { current ->
                        current.copy(
                            pendingImages = current.pendingImages.filterNot { it.id in selectedIds },
                        )
                    }
                }
            }.onFailure(::fail)
        }
    }

    fun steer(text: String) {
        val message = text.trim()
        if (message.isEmpty()) return
        val selected = _state.value.pendingImages
        val images = selected.toRpcImages()
        val selectedIds = selected.mapTo(HashSet()) { it.id }
        viewModelScope.launch {
            repository.send(
                RpcCommand.Steer(
                    message = message,
                    images = images.ifEmpty { null },
                ),
            ).onSuccess {
                if (selectedIds.isNotEmpty()) {
                    _state.update { current ->
                        current.copy(
                            pendingImages = current.pendingImages.filterNot { it.id in selectedIds },
                        )
                    }
                }
            }.onFailure(::fail)
        }
    }

    fun followUp(text: String) {
        val message = text.trim()
        if (message.isEmpty()) return
        val selected = _state.value.pendingImages
        val images = selected.toRpcImages()
        val selectedIds = selected.mapTo(HashSet()) { it.id }
        viewModelScope.launch {
            repository.send(
                RpcCommand.FollowUp(
                    message = message,
                    images = images.ifEmpty { null },
                ),
            ).onSuccess {
                if (selectedIds.isNotEmpty()) {
                    _state.update { current ->
                        current.copy(
                            pendingImages = current.pendingImages.filterNot { it.id in selectedIds },
                        )
                    }
                }
            }.onFailure(::fail)
        }
    }

    fun selectModel(provider: String, modelId: String) {
        if (provider.isBlank() || modelId.isBlank()) return
        AragentLog.i(AragentLog.TAG_UI, "ChatViewModel.selectModel $provider/$modelId")
        viewModelScope.launch {
            repository.request(timeoutMs = 15_000L) { id ->
                RpcCommand.SetModel(id = id, provider = provider, modelId = modelId)
            }
                .onSuccess {
                    _state.update {
                        it.copy(
                            currentModel = "$provider/$modelId",
                            notice = "Model set to $provider/$modelId",
                            error = null,
                        )
                    }
                    refresh()
                }
                .onFailure(::fail)
        }
    }

    fun loadModels() {
        viewModelScope.launch {
            repository.send(RpcCommand.GetAvailableModels()).onFailure(::fail)
        }
    }

    fun abort() {
        AragentLog.i(AragentLog.TAG_UI, "ChatViewModel.abort")
        viewModelScope.launch {
            repository.cancelTurn().onFailure(::fail)
        }
    }

    fun attachImage(
        uri: String,
        mimeType: String = "image/jpeg",
        fileName: String? = null,
        dataUrl: String = uri,
    ) {
        val source = dataUrl.trim()
        if (source.isEmpty()) return
        if (_state.value.pendingImages.size >= MAX_PENDING_IMAGES) {
            _state.update { it.copy(notice = "Maximum $MAX_PENDING_IMAGES attached images") }
            return
        }
        val image = PendingImage(
            id = "image-${imageSeq++}",
            uri = uri,
            mimeType = mimeType,
            fileName = fileName,
            dataUrl = source,
        )
        _state.update { it.copy(pendingImages = it.pendingImages + image) }
    }

    fun removeImage(id: String) {
        _state.update { current ->
            current.copy(pendingImages = current.pendingImages.filterNot { it.id == id })
        }
    }

    fun runBash(command: String) {
        val cmd = command.trim().removePrefix("!").trim()
        if (cmd.isEmpty()) return
        val localId = "bash-${bashSeq++}"
        AragentLog.i(AragentLog.TAG_UI, "ChatViewModel.runBash id=$localId chars=${cmd.length}")
        _state.update { current ->
            current.copy(
                timeline = current.timeline + ChatTimelineItem.BashResult(
                    id = localId,
                    command = cmd,
                    running = true,
                ),
                bashRunning = true,
                error = null,
            )
        }
        viewModelScope.launch {
            repository.request(timeoutMs = 120_000L) { id ->
                RpcCommand.Bash(id = id, command = cmd)
            }
                .onSuccess { frame -> finishBash(localId, frame) }
                .onFailure { error ->
                    val message = if (error is TimeoutCancellationException) {
                        repository.send(RpcCommand.AbortBash())
                        "Timed out after 120s (abort sent)"
                    } else {
                        error.message ?: "bash failed"
                    }
                    finishBash(
                        localId = localId,
                        frame = null,
                        error = message,
                    )
                }
        }
    }

    fun abortBash() {
        viewModelScope.launch {
            repository.send(RpcCommand.AbortBash())
                .onSuccess {
                    _state.update { current ->
                        current.copy(
                            timeline = current.timeline.map { item ->
                                if (item is ChatTimelineItem.BashResult && item.running) {
                                    item.copy(
                                        running = false,
                                        isError = true,
                                        output = item.output.ifEmpty { "" } + "\n(aborted)",
                                    )
                                } else {
                                    item
                                }
                            },
                            bashRunning = false,
                            notice = "Bash aborted",
                        )
                    }
                }
                .onFailure(::fail)
        }
    }

    fun executeSlashCommand(input: String) {
        val raw = input.trim()
        if (!raw.startsWith("/")) return
        val body = raw.removePrefix("/").trim()
        if (body.isEmpty()) return
        val command = body.substringBefore(' ')
        val args = body.substringAfter(' ', "").trim()
        when (command.lowercase()) {
            "new" -> newSession()
            "compact" -> compactNow(args.ifBlank { null })
            "thinking" -> {
                if (args.isBlank()) {
                    val level = _state.value.thinkingLevel ?: "default"
                    _state.update { it.copy(notice = "Thinking level: $level") }
                } else {
                    setThinkingLevel(args)
                }
            }
            "stats" -> loadStats()
            "export" -> exportHtml(args.ifBlank { null })
            "handoff" -> handoff(args.ifBlank { null })
            "rename" -> {
                if (args.isBlank()) {
                    _state.update { it.copy(notice = "Usage: /rename <name>") }
                } else {
                    renameSession(args)
                }
            }
            "help" -> showHelp()
            else -> {
                val known = _state.value.availableCommands.any {
                    it.name.removePrefix("/").equals(command, ignoreCase = true)
                }
                if (known) {
                    sendRawUserMessage(raw)
                } else {
                    _state.update { it.copy(notice = "Unknown command /$command. Try /help") }
                }
            }
        }
    }

    /** Built-in plus runtime-provided commands matching [input], for autocomplete. */
    fun slashSuggestions(input: String): List<ChatSlashCommand> {
        val query = input.trim().removePrefix("/").lowercase()
        val seen = mutableSetOf<String>()
        val merged = (builtinCommands + _state.value.availableCommands)
        return merged.mapNotNull { command ->
            val name = command.name.removePrefix("/")
            if (!seen.add(name.lowercase())) return@mapNotNull null
            command.copy(name = name)
        }.filter { query.isEmpty() || it.name.lowercase().startsWith(query) }
            .take(8)
    }

    fun setThinkingLevel(level: String) {
        val normalized = level.trim().lowercase()
        if (normalized.isEmpty()) return
        viewModelScope.launch {
            repository.send(RpcCommand.SetThinkingLevel(level = normalized))
                .onSuccess {
                    _state.update {
                        it.copy(thinkingLevel = normalized, notice = "Thinking level: $normalized")
                    }
                }
                .onFailure(::fail)
        }
    }

    fun toggleAutoCompaction() {
        val next = !_state.value.autoCompaction
        viewModelScope.launch {
            repository.send(RpcCommand.SetAutoCompaction(enabled = next))
                .onSuccess {
                    _state.update {
                        it.copy(
                            autoCompaction = next,
                            notice = "Auto-compaction ${if (next) "enabled" else "disabled"}",
                        )
                    }
                }
                .onFailure(::fail)
        }
    }

    fun compactNow(customInstructions: String? = null) {
        _state.update { it.copy(compacting = true, error = null) }
        viewModelScope.launch {
            repository.request(timeoutMs = 120_000L) { id ->
                RpcCommand.Compact(id = id, customInstructions = customInstructions)
            }
                .onSuccess {
                    _state.update { it.copy(compacting = false, notice = "Session compacted") }
                }
                .onFailure { error ->
                    _state.update { it.copy(compacting = false) }
                    fail(error)
                }
        }
    }

    fun loadStats() {
        viewModelScope.launch {
            repository.request(timeoutMs = 20_000L) { id -> RpcCommand.GetSessionStats(id = id) }
                .onSuccess { frame ->
                    val stats = parseSessionStats(frame.data ?: frame.result)
                    if (stats != null) {
                        _state.update { it.copy(sessionStats = stats) }
                    } else {
                        _state.update { it.copy(notice = "No session statistics available") }
                    }
                }
                .onFailure(::fail)
        }
    }

    fun exportHtml(outputPath: String? = null) {
        viewModelScope.launch {
            repository.request(timeoutMs = 30_000L) { id ->
                RpcCommand.ExportHtml(id = id, outputPath = outputPath)
            }
                .onSuccess { frame ->
                    val path = extractPath(frame.data ?: frame.result)
                    _state.update {
                        it.copy(
                            exportedHtmlPath = path ?: it.exportedHtmlPath,
                            notice = path?.let { p -> "Exported to $p" } ?: "Session exported",
                        )
                    }
                }
                .onFailure(::fail)
        }
    }

    fun setSubagentSubscription(level: String) {
        val normalized = level.trim().lowercase()
        if (normalized.isEmpty()) return
        viewModelScope.launch {
            repository.send(RpcCommand.SetSubagentSubscription(level = normalized))
                .onSuccess {
                    _state.update {
                        it.copy(
                            subagentSubscription = normalized,
                            notice = "Subagent updates: $normalized",
                        )
                    }
                }
                .onFailure(::fail)
        }
    }

    fun clearStats() {
        _state.update { it.copy(sessionStats = null) }
    }

    fun answerDialog(confirmed: Boolean) {
        val dialog = _state.value.dialog ?: return
        AragentLog.i(AragentLog.TAG_UI, "ChatViewModel.answerDialog id=${dialog.id} confirmed=$confirmed")
        clearDialog()
        viewModelScope.launch {
            repository.respondToDialog(ExtensionUiResponse(id = dialog.id, confirmed = confirmed))
                .onFailure(::fail)
        }
    }

    fun answerDialogValue(value: String) {
        val dialog = _state.value.dialog ?: return
        AragentLog.i(AragentLog.TAG_UI, "ChatViewModel.answerDialogValue id=${dialog.id}")
        clearDialog()
        viewModelScope.launch {
            repository.respondToDialog(ExtensionUiResponse(id = dialog.id, value = value))
                .onFailure(::fail)
        }
    }

    fun cancelDialog() {
        val dialog = _state.value.dialog ?: return
        AragentLog.i(AragentLog.TAG_UI, "ChatViewModel.cancelDialog id=${dialog.id}")
        clearDialog()
        viewModelScope.launch {
            repository.respondToDialog(ExtensionUiResponse(id = dialog.id, cancelled = true))
                .onFailure(::fail)
        }
    }

    fun dismissError() {
        _state.update { it.copy(error = null) }
    }

    fun dismissNotice() {
        _state.update { it.copy(notice = null) }
    }

    private fun newSession() {
        viewModelScope.launch {
            repository.send(RpcCommand.NewSession())
                .onSuccess {
                    _state.update { current ->
                        current.copy(
                            timeline = emptyList(),
                            dialog = null,
                            streaming = false,
                            contextUsage = null,
                            compacting = false,
                            bashRunning = false,
                            subagents = emptyList(),
                            sessionStats = null,
                            exportedHtmlPath = null,
                            queuedCount = 0,
                            pendingImages = emptyList(),
                            notice = "New session started",
                            error = null,
                        )
                    }
                    refresh()
                }
                .onFailure(::fail)
        }
    }

    private fun renameSession(name: String) {
        viewModelScope.launch {
            repository.send(RpcCommand.SetSessionName(name = name))
                .onSuccess { _state.update { it.copy(notice = "Session renamed to $name") } }
                .onFailure(::fail)
        }
    }

    private fun handoff(customInstructions: String?) {
        viewModelScope.launch {
            repository.request(timeoutMs = 60_000L) { id ->
                RpcCommand.Handoff(id = id, customInstructions = customInstructions)
            }
                .onSuccess { frame ->
                    val savedPath = (frame.data as? JsonObject)?.str("savedPath", "path")
                    _state.update {
                        it.copy(
                            notice = savedPath?.let { path ->
                                "Handoff saved: ${path.substringAfterLast('/')}"
                            } ?: "Handoff started",
                            error = null,
                        )
                    }
                    refresh()
                }
                .onFailure(::fail)
        }
    }

    private fun showHelp() {
        val names = (builtinCommands + _state.value.availableCommands)
            .map { "/${it.name.removePrefix("/")}" }
            .distinct()
        _state.update { it.copy(notice = "Commands: ${names.joinToString(" ")}") }
    }

    private fun sendRawUserMessage(message: String) {
        _state.update { current ->
            current.copy(
                timeline = current.timeline + ChatTimelineItem.Message(
                    ChatMessage(
                        id = "local-${localEchoSeq++}",
                        role = "user",
                        text = message,
                    ),
                ),
                streaming = true,
                error = null,
            )
        }
        viewModelScope.launch {
            repository.send(RpcCommand.Prompt(message = message)).onFailure(::fail)
        }
    }

    private fun handleFrame(frame: RpcFrame) {
        when (frame.type) {
            RpcFrameTypes.READY -> {
                _state.update { it.copy(ready = true, error = null) }
                refresh()
                viewModelScope.launch {
                    repository.send(RpcCommand.GetAvailableModels())
                }
            }
            RpcFrameTypes.RESPONSE -> {
                if (frame.success == false) {
                    failMessage(frame.error ?: "command failed")
                } else {
                    when (frame.command) {
                        "get_available_models" -> applyAvailableModels(frame.data)
                        "get_available_commands" -> applyAvailableCommands(frame.data)
                        "get_subagents" -> applySubagents(frame.data)
                    }
                }
            }
            RpcFrameTypes.MESSAGE_START -> frame.message?.let { upsertMessage(it, streaming = true) }
            RpcFrameTypes.MESSAGE_UPDATE -> handleMessageUpdate(frame)
            RpcFrameTypes.MESSAGE_END -> frame.message?.let { upsertMessage(it, streaming = false) }
            RpcFrameTypes.AGENT_END -> _state.update { it.copy(streaming = false) }
            RpcFrameTypes.TOOL_START -> startTool(frame)
            RpcFrameTypes.TOOL_UPDATE -> updateTool(frame)
            RpcFrameTypes.TOOL_END -> endTool(frame)
            RpcFrameTypes.EXTENSION_UI_REQUEST -> handleUiFrame(frame)
            RpcFrameTypes.AUTO_COMPACTION_START -> _state.update {
                it.copy(compacting = true, notice = "Compacting context…")
            }
            RpcFrameTypes.AUTO_COMPACTION_END -> {
                val failure = frame.errorMessage
                    ?: frame.error
                    ?: if (frame.aborted == true) {
                        "compaction aborted"
                    } else if (frame.success == false) {
                        "compaction failed"
                    } else {
                        null
                    }
                _state.update {
                    it.copy(
                        compacting = false,
                        notice = failure?.let { error -> "Compaction failed: $error" }
                            ?: "Context compacted",
                    )
                }
            }
            RpcFrameTypes.AUTO_RETRY_START -> {
                val text = frame.errorMessage ?: frameText(frame.message) ?: "Retrying request…"
                _state.update { it.copy(notice = text) }
            }
            RpcFrameTypes.AUTO_RETRY_END -> {
                val text = frame.finalError
                    ?: frame.errorMessage
                    ?: frame.error
                    ?: frameText(frame.message)
                    ?: if (frame.success == false) "Retry failed" else null
                _state.update { it.copy(notice = text ?: "Retry finished") }
            }
            RpcFrameTypes.SUBAGENT_LIFECYCLE -> handleSubagentLifecycle(frame)
            RpcFrameTypes.SUBAGENT_PROGRESS -> handleSubagentProgress(frame)
            RpcFrameTypes.SUBAGENT_EVENT -> handleSubagentEvent(frame)
            RpcFrameTypes.SUBAGENT_START -> upsertSubagent(frame, "running")
            RpcFrameTypes.SUBAGENT_UPDATE -> upsertSubagent(frame, null)
            RpcFrameTypes.SUBAGENT_END -> upsertSubagent(
                frame = frame,
                defaultStatus = if (frame.isError) "error" else "done",
            )
        }
    }

    private fun applyAvailableModels(data: JsonElement?) {
        val models = parseModelOptions(data)
        if (models.isNotEmpty()) {
            _state.update { it.copy(availableModels = models) }
        }
    }

    private fun parseModelOptions(data: JsonElement?): List<ChatModelOption> {
        val array = when (data) {
            is JsonArray -> data
            is JsonObject -> data["models"] as? JsonArray
            else -> null
        } ?: return emptyList()
        return array.mapNotNull { item ->
            val obj = item as? JsonObject ?: return@mapNotNull null
            val provider = obj["provider"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null
            val id = obj["id"]?.jsonPrimitive?.contentOrNull
                ?: obj["modelId"]?.jsonPrimitive?.contentOrNull
                ?: return@mapNotNull null
            ChatModelOption(provider = provider, modelId = id)
        }
    }

    private fun applyAvailableCommands(data: JsonElement?) {
        val array = when (data) {
            is JsonArray -> data
            is JsonObject -> (data["commands"] ?: data["availableCommands"]) as? JsonArray
            else -> null
        } ?: return
        val commands = array.mapNotNull { element ->
            when (element) {
                is JsonPrimitive -> element.contentOrNull?.takeIf { it.isNotBlank() }?.let {
                    ChatSlashCommand(name = it.removePrefix("/"))
                }
                is JsonObject -> {
                    val name = element.str("name", "command", "id")
                        ?.removePrefix("/")
                        ?.takeIf { it.isNotBlank() }
                        ?: return@mapNotNull null
                    ChatSlashCommand(
                        name = name,
                        description = element.str("description", "summary") ?: "",
                        source = element.str("source", "origin"),
                    )
                }
                else -> null
            }
        }
        if (commands.isNotEmpty()) {
            _state.update { it.copy(availableCommands = commands) }
        }
    }

    private fun applySubagents(data: JsonElement?) {
        val array = when (data) {
            is JsonArray -> data
            is JsonObject -> (data["subagents"] ?: data["agents"]) as? JsonArray
            else -> null
        } ?: return
        val parsed = array.mapNotNull { element ->
            (element as? JsonObject)?.let { parseSubagent(it, null) }
        }
        if (parsed.isEmpty()) return
        _state.update { current ->
            val merged = current.subagents.toMutableList()
            for (item in parsed) {
                val index = merged.indexOfFirst { it.id == item.id }
                if (index >= 0) merged[index] = item else merged += item
            }
            current.copy(subagents = merged)
        }
    }

    private fun parseSubagent(
        obj: JsonObject,
        defaultStatus: String?,
    ): SubagentItem? {
        val id = obj.str("id", "subagentId", "agentId") ?: return null
        return SubagentItem(
            id = id,
            name = obj.str("name", "title", "type", "agent") ?: id,
            status = obj.str("status", "state") ?: defaultStatus ?: "running",
            message = obj.str("message", "description", "task", "result") ?: "",
            updatedAt = System.currentTimeMillis(),
        )
    }

    private fun upsertSubagent(frame: RpcFrame, defaultStatus: String?) {
        val payload = (frame.data as? JsonObject)
            ?: (frame.message as? JsonObject)
            ?: (frame.result as? JsonObject)
        val title = frame.title
        val item = payload?.let { obj ->
            val merged = obj.toMutableMap()
            if (!obj.containsKey("id") && !obj.containsKey("subagentId")) {
                val fallback = frame.targetId ?: frame.id
                if (fallback != null) merged["id"] = JsonPrimitive(fallback)
            }
            if (!obj.containsKey("name") && title != null) {
                merged["name"] = JsonPrimitive(title)
            }
            parseSubagent(JsonObject(merged), defaultStatus)
        } ?: run {
            val id = frame.targetId ?: frame.id ?: return
            SubagentItem(
                id = id,
                name = frame.title ?: id,
                status = defaultStatus ?: "running",
                message = frameText(frame.message) ?: "",
                updatedAt = System.currentTimeMillis(),
            )
        }
        _state.update { current ->
            val existingIndex = current.subagents.indexOfFirst { it.id == item.id }
            val updated = if (existingIndex >= 0) {
                val existing = current.subagents[existingIndex]
                current.subagents.toMutableList().apply {
                    this[existingIndex] = item.copy(
                        name = item.name.ifBlank { existing.name },
                        message = item.message.ifBlank { existing.message },
                        status = if (defaultStatus == null) {
                            item.status.ifBlank { existing.status }
                        } else {
                            item.status
                        },
                    )
                }
            } else {
                current.subagents + item
            }
            current.copy(subagents = updated)
        }
    }

    private fun handleSubagentLifecycle(frame: RpcFrame) {
        val payload = frame.payload as? JsonObject ?: return
        val id = payload.str("id") ?: return
        val status = when (val raw = payload.str("status")) {
            null, "started" -> "running"
            else -> raw
        }
        applySubagentUpdate(
            id = id,
            name = payload.str("agent", "name") ?: "",
            status = status,
            message = payload.str("description", "task") ?: "",
        )
    }

    private fun handleSubagentProgress(frame: RpcFrame) {
        val payload = frame.payload as? JsonObject ?: return
        val merged = payload.toMutableMap()
        (payload["progress"] as? JsonObject)?.forEach { (key, value) -> merged[key] = value }
        val progress = JsonObject(merged)
        val id = progress.str("id", "subagentId", "agentId") ?: return
        applySubagentUpdate(
            id = id,
            name = progress.str("name", "agent") ?: "",
            status = progress.str("status"),
            message = progress.str("description", "assignment", "task") ?: "",
        )
    }

    private fun handleSubagentEvent(frame: RpcFrame) {
        val payload = frame.payload as? JsonObject ?: return
        val id = payload.str("id") ?: return
        val event = payload["event"] as? JsonObject
        val text = event?.str("error", "status")
            ?: (event?.get("message") as? JsonObject)?.get("content")?.textContent()
                ?.takeIf { it.isNotBlank() }
        _state.update { current ->
            val index = current.subagents.indexOfFirst { it.id == id }
            if (index < 0) {
                current
            } else {
                val existing = current.subagents[index]
                current.copy(
                    subagents = current.subagents.toMutableList().apply {
                        this[index] = existing.copy(
                            message = text ?: existing.message,
                            updatedAt = System.currentTimeMillis(),
                        )
                    },
                )
            }
        }
    }

    private fun applySubagentUpdate(
        id: String,
        name: String,
        status: String?,
        message: String,
    ) {
        _state.update { current ->
            val index = current.subagents.indexOfFirst { it.id == id }
            if (index < 0) {
                current.copy(
                    subagents = current.subagents + SubagentItem(
                        id = id,
                        name = name.ifBlank { id },
                        status = status ?: "running",
                        message = message,
                        updatedAt = System.currentTimeMillis(),
                    ),
                )
            } else {
                val existing = current.subagents[index]
                current.copy(
                    subagents = current.subagents.toMutableList().apply {
                        this[index] = existing.copy(
                            name = name.ifBlank { existing.name },
                            status = status ?: existing.status,
                            message = message.ifBlank { existing.message },
                            updatedAt = System.currentTimeMillis(),
                        )
                    },
                )
            }
        }
    }

    private fun parseSessionStats(element: JsonElement?): SessionStatsSummary? {
        val obj = when (element) {
            is JsonObject -> (element["stats"] as? JsonObject) ?: element
            else -> return null
        }
        val nestedTokens = obj["tokens"] as? JsonObject
        return SessionStatsSummary(
            totalMessages = obj.int("totalMessages", "messages", "messageCount") ?: 0,
            userMessages = obj.int("userMessages", "userMessageCount") ?: 0,
            assistantMessages = obj.int("assistantMessages", "assistantMessageCount") ?: 0,
            toolCalls = obj.int("toolCalls", "toolCallCount", "tools") ?: 0,
            tokensIn = obj.long("tokensIn", "inputTokens", "promptTokens")
                ?: nestedTokens?.long("input", "inputTokens") ?: 0L,
            tokensOut = obj.long("tokensOut", "outputTokens", "completionTokens")
                ?: nestedTokens?.long("output", "outputTokens") ?: 0L,
            costUsd = obj.double("costUsd", "cost", "totalCost") ?: 0.0,
            durationMs = obj.long("durationMs", "duration", "elapsedMs") ?: 0L,
        )
    }

    private fun finishBash(
        localId: String,
        frame: RpcFrame?,
        error: String? = null,
    ) {
        val payload = (frame?.data as? JsonObject) ?: (frame?.result as? JsonObject)
        val output = payload?.str("output", "stdout", "content", "result")
            ?: frame?.data?.let { if (it is JsonPrimitive) it.contentOrNull else null }
            ?: frame?.result?.let { if (it is JsonPrimitive) it.contentOrNull else null }
            ?: ""
        val exitCode = payload?.int("exitCode", "exit_code", "code")
        val cancelled = payload?.bool("cancelled") ?: (frame?.cancelled == true)
        val isError = cancelled ||
            error != null ||
            (frame?.isError ?: false) ||
            (payload?.bool("isError", "error") ?: false) ||
            (exitCode != null && exitCode != 0)
        val finalOutput = when {
            error != null && output.isBlank() -> error
            error != null -> "$output\n$error"
            else -> output
        }.let { text ->
            if (cancelled && !text.trimEnd().endsWith("(aborted)")) {
                if (text.isBlank()) "(cancelled)" else "$text (cancelled)"
            } else {
                text
            }
        }
        _state.update { current ->
            val timeline = current.timeline.map { item ->
                if (item is ChatTimelineItem.BashResult && item.id == localId) {
                    val alreadyAborted = item.isError && !item.running
                    if (alreadyAborted && error == null && !isError) {
                        item
                    } else {
                        item.copy(
                            output = finalOutput,
                            running = false,
                            exitCode = exitCode,
                            isError = isError,
                        )
                    }
                } else {
                    item
                }
            }
            current.copy(
                timeline = timeline,
                bashRunning = timeline.any {
                    it is ChatTimelineItem.BashResult && it.running
                },
            )
        }
    }

    private fun handleUiFrame(frame: RpcFrame) {
        when (frame.method) {
            RpcFrameTypes.EXTENSION_UI_CANCEL -> {
                if (frame.targetId != null && _state.value.dialog?.id == frame.targetId) {
                    clearDialog()
                }
            }
            "notify" -> {
                val text = when (val message = frame.message) {
                    is JsonPrimitive -> message.contentOrNull
                    null -> null
                    else -> message.toString()
                }
                if (!text.isNullOrBlank()) {
                    _state.update { it.copy(notice = text) }
                }
            }
        }
    }

    private fun showDialog(request: ExtensionUiRequest) {
        clearDialog()
        _state.update { it.copy(dialog = request) }
        val timeout = request.timeout ?: return
        if (timeout <= 0) return
        dialogTimeoutJob = viewModelScope.launch {
            delay(timeout)
            if (_state.value.dialog?.id == request.id) {
                clearDialog()
            }
        }
    }

    private fun clearDialog() {
        dialogTimeoutJob?.cancel()
        dialogTimeoutJob = null
        _state.update { it.copy(dialog = null) }
    }

    private fun handleMessageUpdate(frame: RpcFrame) {
        val event = frame.delta() ?: return
        val text = event.delta ?: return
        when (event.type) {
            "text_delta" -> appendDelta(text, thinking = false)
            "thinking_delta" -> appendDelta(text, thinking = true)
        }
    }

    private fun appendDelta(text: String, thinking: Boolean) {
        _state.update { current ->
            val timeline = current.timeline.toMutableList()
            val index = timeline.indexOfLast { it is ChatTimelineItem.Message && it.message.streaming }
            if (index >= 0) {
                val existing = (timeline[index] as ChatTimelineItem.Message).message
                val updated = if (thinking) {
                    existing.copy(thinking = existing.thinking + text)
                } else {
                    existing.copy(text = existing.text + text)
                }
                timeline[index] = ChatTimelineItem.Message(updated)
            } else {
                timeline += ChatTimelineItem.Message(
                    ChatMessage(
                        id = "streaming-assistant-${timeline.size}",
                        role = "assistant",
                        text = if (thinking) "" else text,
                        thinking = if (thinking) text else "",
                        streaming = true,
                    ),
                )
            }
            current.copy(timeline = timeline, streaming = true)
        }
    }

    private fun upsertMessage(element: JsonElement, streaming: Boolean) {
        val parsed = toMessageWithTools(element) ?: return
        if (parsed.role == "toolResult") {
            applyToolResultMessage(element)
            return
        }
        _state.update { current ->
            val timeline = current.timeline.toMutableList()
            if (parsed.role == "user") {
                val echo = timeline.indexOfLast {
                    it is ChatTimelineItem.Message &&
                        it.message.role == "user" &&
                        it.message.id.startsWith("local-") &&
                        it.message.text == parsed.text
                }
                if (echo >= 0) timeline.removeAt(echo)
            }
            val message = ChatMessage(
                id = parsed.id,
                role = parsed.role,
                text = parsed.text,
                thinking = parsed.thinking,
                streaming = streaming,
            )
            val streamingIndex = timeline.indexOfLast {
                it is ChatTimelineItem.Message && it.message.streaming
            }
            val shouldRenderMessage = message.text.isNotEmpty() || message.thinking.isNotEmpty() || streaming
            when {
                streamingIndex >= 0 && message.role == "assistant" -> {
                    if (shouldRenderMessage) {
                        timeline[streamingIndex] = ChatTimelineItem.Message(message)
                    } else {
                        timeline.removeAt(streamingIndex)
                    }
                }
                shouldRenderMessage -> {
                    val existing = timeline.indexOfFirst {
                        it is ChatTimelineItem.Message && it.message.id == message.id
                    }
                    if (existing >= 0) {
                        timeline[existing] = ChatTimelineItem.Message(message)
                    } else {
                        timeline += ChatTimelineItem.Message(message)
                    }
                }
            }
            current.copy(
                timeline = timeline,
                streaming = streaming && message.role == "assistant",
            )
        }
    }

    private fun applyToolResultMessage(element: JsonElement) {
        val obj = element as? JsonObject ?: return
        val callId = obj["toolCallId"]?.jsonPrimitive?.contentOrNull ?: return
        val output = obj["content"]?.textContent().orEmpty()
        val isError = obj["isError"]?.jsonPrimitive?.booleanOrNull ?: false
        _state.update { current ->
            current.copy(
                timeline = current.timeline.map { item ->
                    if (item is ChatTimelineItem.Tool && item.tool.id == callId) {
                        ChatTimelineItem.Tool(
                            item.tool.copy(output = output, running = false, isError = isError),
                        )
                    } else {
                        item
                    }
                },
            )
        }
    }

    private fun startTool(frame: RpcFrame) {
        val id = frame.toolCallId ?: return
        val name = frame.toolName ?: "tool"
        val argsRaw = frame.args?.toString().orEmpty()
        val tool = ToolRun(
            id = id,
            name = name,
            args = argsRaw,
            argsSummary = summarizeToolArgs(name, frame.args),
        )
        _state.update { current ->
            val timeline = current.timeline.toMutableList()
            val existing = timeline.indexOfFirst { it is ChatTimelineItem.Tool && it.tool.id == id }
            if (existing >= 0) {
                timeline[existing] = ChatTimelineItem.Tool(tool)
            } else {
                timeline += ChatTimelineItem.Tool(tool)
            }
            current.copy(timeline = timeline)
        }
    }

    private fun updateTool(frame: RpcFrame) {
        val id = frame.toolCallId ?: return
        val output = (frame.partialResult as? JsonObject)?.get("content")?.textContent()
            ?: frame.partialResult?.toString()
            ?: return
        _state.update { current ->
            current.copy(
                timeline = current.timeline.map { item ->
                    if (item is ChatTimelineItem.Tool && item.tool.id == id) {
                        ChatTimelineItem.Tool(item.tool.copy(output = output))
                    } else {
                        item
                    }
                },
            )
        }
    }

    private fun endTool(frame: RpcFrame) {
        val id = frame.toolCallId ?: return
        val result = frame.result
        val output = (result as? JsonObject)?.get("content")?.textContent()
            ?: result?.toString().orEmpty()
        _state.update { current ->
            current.copy(
                timeline = current.timeline.map { item ->
                    if (item is ChatTimelineItem.Tool && item.tool.id == id) {
                        ChatTimelineItem.Tool(
                            item.tool.copy(output = output, running = false, isError = frame.isError),
                        )
                    } else {
                        item
                    }
                },
            )
        }
    }

    private fun applyMessageSnapshot(element: JsonElement) {
        val array = when (element) {
            is JsonArray -> element
            is JsonObject -> element["messages"] as? JsonArray
                ?: ((element["data"] as? JsonObject)?.get("messages") as? JsonArray)
            else -> null
        } ?: return

        val rebuilt = mutableListOf<ChatTimelineItem>()
        for (raw in array) {
            val obj = raw as? JsonObject ?: continue
            val role = obj["role"]?.jsonPrimitive?.contentOrNull ?: continue
            if (role == "toolResult") {
                val callId = obj["toolCallId"]?.jsonPrimitive?.contentOrNull ?: continue
                val output = obj["content"]?.textContent().orEmpty()
                val isError = obj["isError"]?.jsonPrimitive?.booleanOrNull ?: false
                val idx = rebuilt.indexOfLast { it is ChatTimelineItem.Tool && it.tool.id == callId }
                if (idx >= 0) {
                    val existing = (rebuilt[idx] as ChatTimelineItem.Tool).tool
                    rebuilt[idx] = ChatTimelineItem.Tool(
                        existing.copy(output = output, running = false, isError = isError),
                    )
                }
                continue
            }
            val parsed = toMessageWithTools(obj) ?: continue
            if (parsed.text.isNotEmpty() || parsed.thinking.isNotEmpty()) {
                rebuilt += ChatTimelineItem.Message(
                    ChatMessage(
                        id = parsed.id,
                        role = parsed.role,
                        text = parsed.text,
                        thinking = parsed.thinking,
                    ),
                )
            }
            for (tool in parsed.toolCalls) {
                rebuilt += ChatTimelineItem.Tool(tool)
            }
        }
        _state.update { it.copy(timeline = rebuilt) }
    }

    private fun applyStateSnapshot(element: JsonElement) {
        val objectValue = element as? JsonObject ?: return
        val modelObj = objectValue["model"] as? JsonObject
        val modelLabel = modelObj?.let {
            val provider = it["provider"]?.jsonPrimitive?.contentOrNull
            val id = it["id"]?.jsonPrimitive?.contentOrNull
                ?: it["modelId"]?.jsonPrimitive?.contentOrNull
            if (provider != null && id != null) "$provider/$id" else null
        }
        val thinkingLevel = objectValue["thinkingLevel"]?.jsonPrimitive?.contentOrNull
        val streaming = objectValue["isStreaming"]?.jsonPrimitive?.booleanOrNull ?: false
        val contextUsage = parseContextUsage(
            objectValue["contextUsage"] ?: objectValue["context"] ?: objectValue["usage"],
        )
        val compacting = objectValue.bool("isCompacting", "compacting")
        val autoCompaction = objectValue.bool("autoCompactionEnabled", "autoCompaction")
        val queuedCount = objectValue.int("queuedMessageCount", "queuedCount", "queueSize")
        val subagentSubscription = objectValue.str("subagentSubscription", "subagentLevel")
        _state.update {
            it.copy(
                streaming = streaming,
                currentModel = modelLabel ?: it.currentModel,
                thinkingLevel = thinkingLevel ?: it.thinkingLevel,
                contextUsage = contextUsage ?: it.contextUsage,
                compacting = compacting ?: it.compacting,
                autoCompaction = autoCompaction ?: it.autoCompaction,
                queuedCount = queuedCount ?: it.queuedCount,
                subagentSubscription = subagentSubscription ?: it.subagentSubscription,
            )
        }
    }

    private fun parseContextUsage(element: JsonElement?): ContextUsageSummary? {
        return when (element) {
            is JsonPrimitive -> element.longOrNull?.let { ContextUsageSummary(usedTokens = it) }
            is JsonObject -> {
                val used = element.long("usedTokens", "tokensUsed", "used", "contextTokens", "tokens")
                val max = element.long("maxTokens", "limit", "total", "contextWindow", "window")
                val percent = element.float("percent", "percentage", "usagePercent")
                val message = element.str("message", "status", "label") ?: ""
                if (used == null && max == null && percent == null && message.isEmpty()) {
                    null
                } else {
                    val maxTokens = max ?: 0L
                    val usedTokens = used ?: 0L
                    ContextUsageSummary(
                        usedTokens = usedTokens,
                        maxTokens = maxTokens,
                        percent = percent ?: if (maxTokens > 0L) {
                            (usedTokens.toFloat() / maxTokens.toFloat()) * 100f
                        } else {
                            0f
                        },
                        message = message,
                    )
                }
            }
            else -> null
        }
    }

    private fun extractPath(element: JsonElement?): String? = when (element) {
        is JsonPrimitive -> element.contentOrNull
        is JsonObject -> element.str("path", "outputPath", "file", "htmlPath")
            ?: (element["result"] as? JsonPrimitive)?.contentOrNull
        else -> null
    }

    private fun frameText(element: JsonElement?): String? = when (element) {
        is JsonPrimitive -> element.contentOrNull
        is JsonObject -> element.str("message", "text", "error", "status")
            ?: element.toString()
        else -> null
    }

    private fun List<PendingImage>.toRpcImages(): List<RpcImage> = mapNotNull { image ->
        val raw = (image.dataUrl ?: image.uri).trim()
        if (raw.isEmpty()) return@mapNotNull null
        val data = raw.substringAfter("base64,", raw)
        RpcImage(mimeType = image.mimeType, data = data)
    }

    private data class ParsedMessage(
        val id: String,
        val role: String,
        val text: String,
        val thinking: String,
        val toolCalls: List<ToolRun>,
    )

    private fun toMessageWithTools(element: JsonElement): ParsedMessage? {
        val objectValue = element as? JsonObject ?: return null
        val role = objectValue["role"]?.jsonPrimitive?.contentOrNull ?: return null
        val content = objectValue["content"]
        val text = content?.textContent().orEmpty()
        val thinking = content?.thinkingContent().orEmpty()
        val timestamp = objectValue["timestamp"]?.jsonPrimitive?.contentOrNull
        val id = objectValue["id"]?.jsonPrimitive?.contentOrNull
            ?: "message-$role-${timestamp ?: (text + thinking).hashCode()}"
        val toolCalls = (content as? JsonArray)?.mapNotNull { block ->
            val blockObj = block as? JsonObject ?: return@mapNotNull null
            if (blockObj["type"]?.jsonPrimitive?.contentOrNull != "toolCall") return@mapNotNull null
            val callId = blockObj["id"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null
            val name = blockObj["name"]?.jsonPrimitive?.contentOrNull ?: "tool"
            val argsElem = blockObj["arguments"]
            ToolRun(
                id = callId,
                name = name,
                args = argsElem?.toString().orEmpty(),
                argsSummary = summarizeToolArgs(name, argsElem),
                running = false,
            )
        }.orEmpty()
        return ParsedMessage(id = id, role = role, text = text, thinking = thinking, toolCalls = toolCalls)
    }

    private fun summarizeToolArgs(toolName: String, args: JsonElement?): String {
        val obj = args as? JsonObject ?: return args?.toString()?.take(64).orEmpty()
        val preferredKeys = when (toolName.lowercase()) {
            "read", "write", "edit" -> listOf("path", "file", "filePath")
            "bash", "shell" -> listOf("command", "cmd")
            "grep", "glob" -> listOf("pattern", "path", "query")
            "eval" -> listOf("language", "title")
            "web_search" -> listOf("query")
            "web_fetch" -> listOf("url")
            else -> listOf("path", "command", "pattern", "query", "title", "url")
        }
        for (key in preferredKeys) {
            val value = (obj[key] as? JsonPrimitive)?.contentOrNull?.trim()
            if (!value.isNullOrEmpty()) {
                return value.lineSequence().firstOrNull().orEmpty().take(72)
            }
        }
        return obj.entries.firstOrNull()?.let { (k, v) ->
            val str = (v as? JsonPrimitive)?.contentOrNull ?: v.toString()
            "$k: ${str.lineSequence().firstOrNull().orEmpty().take(56)}"
        }.orEmpty()
    }

    private fun fail(error: Throwable) {
        AragentLog.w(AragentLog.TAG_UI, "ChatViewModel error", error)
        _state.update { it.copy(error = error.message ?: error::class.simpleName ?: "agent error") }
    }

    private fun failMessage(message: String) {
        AragentLog.w(AragentLog.TAG_UI, "ChatViewModel error: $message")
        _state.update {
            it.copy(
                streaming = false,
                error = message,
            )
        }
    }
    private companion object {
        const val MAX_PENDING_IMAGES = 5
    }
}

private fun JsonObject.str(vararg keys: String): String? = keys.firstNotNullOfOrNull { key ->
    (this[key] as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
}

private fun JsonObject.bool(vararg keys: String): Boolean? = keys.firstNotNullOfOrNull { key ->
    (this[key] as? JsonPrimitive)?.booleanOrNull
}

private fun JsonObject.long(vararg keys: String): Long? = keys.firstNotNullOfOrNull { key ->
    (this[key] as? JsonPrimitive)?.longOrNull
}

private fun JsonObject.int(vararg keys: String): Int? = keys.firstNotNullOfOrNull { key ->
    (this[key] as? JsonPrimitive)?.intOrNull
}

private fun JsonObject.double(vararg keys: String): Double? = keys.firstNotNullOfOrNull { key ->
    (this[key] as? JsonPrimitive)?.doubleOrNull
}

private fun JsonObject.float(vararg keys: String): Float? = keys.firstNotNullOfOrNull { key ->
    (this[key] as? JsonPrimitive)?.floatOrNull
}
