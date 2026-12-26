package dev.aragent.feature.chat

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatModelCost
import dev.aragent.core.chatui.ChatModelOption
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ToolRun
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.net.isSafeHttpsUrl
import dev.aragent.core.data.rpc.AgentRepository
import dev.aragent.core.data.rpc.ExtensionUiRequest
import dev.aragent.core.data.rpc.ExtensionUiResponse
import dev.aragent.core.data.rpc.InspectorSection
import dev.aragent.core.data.rpc.RpcCommand
import dev.aragent.core.data.rpc.RpcFrame
import dev.aragent.core.data.rpc.RpcFrameTypes
import dev.aragent.core.data.rpc.RpcImage
import dev.aragent.core.data.rpc.RpcTodoItem
import dev.aragent.core.data.rpc.RpcTodoPhase
import dev.aragent.core.data.rpc.delta
import dev.aragent.core.data.rpc.parseInspectorSnapshot
import dev.aragent.core.data.rpc.parseSessionTree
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
import kotlinx.serialization.json.JsonNull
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
    private var hasToolTodoPhases = false
    private var messagesPageEpoch = 0
    private var btwRequestId = 0L
    private var bashSeq = 0
    private var imageSeq = 0
    private var dialogTimeoutJob: Job? = null
    private var branchGeneration = 0L
    private var sessionTreeTimeout: Job? = null
    private var mcpRequestSeq = 0
    private val mcpPendingRequests = mutableMapOf<String, String>()

    /** Exposed for tests: RPC request id -> MCP server name. */
    internal val mcpPendingRequestServers: Map<String, String>
        get() = mcpPendingRequests.toMap()

    private val SESSION_TRANSITION_COMMANDS = setOf(
        "switch_session",
        "new_session",
        "fork",
        "branch",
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
        messagesPageEpoch += 1
        _state.update {
            it.copy(messagesNextCursor = null, loadingMessagesPage = false)
        }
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
        loadSubagents()
        loadInspector()
    }

    /** Single entry point for the composer: routes queue shorthand, `!`/`!!` bash and `/` commands. */
    fun submit(text: String) {
        val raw = text.trim()
        when {
            raw.startsWith("->") -> steer(raw.removePrefix("->").trim())
            raw.startsWith("=>") -> followUp(raw.removePrefix("=>").trim())
            else -> sendPrompt(raw)
        }
    }

    fun sendPrompt(text: String) {
        val message = text.trim()
        if (message.isEmpty()) return
        when {
            message.startsWith("!!") -> {
                runBash(message.removePrefix("!!"), excludeFromContext = true)
                return
            }
            message.startsWith("!") -> {
                runBash(message.removePrefix("!"), excludeFromContext = false)
                return
            }
            message.startsWith("/") -> {
                executeSlashCommand(message)
                return
            }
        }
        dismissErrorBanner()
        recordPrompt(message)
        val selected = _state.value.pendingImages
        val images = selected.toRpcImages()
        val selectedIds = selected.mapTo(HashSet()) { it.id }
        invalidateMessagesPaging()
        AragentLog.i(
            AragentLog.TAG_UI,
            "ChatViewModel.sendPrompt chars=${message.length} images=${images.size}",
        )
        echoUserMessage(message)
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

    fun abortAndPrompt(text: String) {
        val message = text.trim()
        if (message.isEmpty()) return
        dismissErrorBanner()
        recordPrompt(message)
        val selected = _state.value.pendingImages
        val images = selected.toRpcImages()
        val selectedIds = selected.mapTo(HashSet()) { it.id }
        invalidateMessagesPaging()
        echoUserMessage(message)
        viewModelScope.launch {
            repository.send(
                RpcCommand.AbortAndPrompt(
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
        invalidateMessagesPaging()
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
                refreshQueue()
            }.onFailure(::fail)
        }
    }

    fun followUp(text: String) {
        val message = text.trim()
        if (message.isEmpty()) return
        val selected = _state.value.pendingImages
        val images = selected.toRpcImages()
        val selectedIds = selected.mapTo(HashSet()) { it.id }
        invalidateMessagesPaging()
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
                refreshQueue()
            }.onFailure(::fail)
        }
    }

    fun retryLastTurn() {
        val prompt = _state.value.timeline.asReversed()
            .mapNotNull { (it as? ChatTimelineItem.Message)?.message }
            .firstOrNull { it.role == "user" && it.text.isNotBlank() }
            ?.text
            ?: return
        if (_state.value.streaming) abortAndPrompt(prompt) else sendPrompt(prompt)
    }

    fun dismissTurnError() {
        val errorId = _state.value.activeTurnError()?.id ?: return
        _state.update { it.copy(errorBannerDismissedFor = errorId) }
    }

    fun dismissTodoReminder() {
        _state.update { it.copy(todoReminder = null) }
    }

    fun setTodos(phases: List<RpcTodoPhase>) {
        viewModelScope.launch {
            repository.request(timeoutMs = 15_000L) { requestId ->
                RpcCommand.SetTodos(id = requestId, phases = phases)
            }.onSuccess {
                hasToolTodoPhases = true
                _state.update { it.copy(todoPhases = phases) }
            }.onFailure(::fail)
        }
    }

    fun refreshQueue() {
        viewModelScope.launch {
            repository.request(timeoutMs = 15_000L) { requestId ->
                RpcCommand.GetQueue(id = requestId)
            }.onSuccess { frame ->
                applyQueue(frame.data as? JsonObject)
            }
        }
    }

    fun removeQueued(queue: String, index: Int) {
        viewModelScope.launch {
            repository.request(timeoutMs = 15_000L) { requestId ->
                RpcCommand.RemoveQueued(id = requestId, queue = queue, index = index)
            }.onSuccess { frame ->
                applyQueue(frame.data as? JsonObject)
                _state.update { it.copy(notice = "Removed queued message") }
            }.onFailure(::fail)
        }
    }

    fun loadContextBreakdown() {
        viewModelScope.launch {
            repository.request(timeoutMs = 15_000L) { requestId ->
                RpcCommand.GetContextBreakdown(id = requestId)
            }.onSuccess { frame ->
                val data = frame.data as? JsonObject ?: return@onSuccess
                val categories = (data["categories"] as? JsonArray).orEmpty().mapNotNull { element ->
                    val category = element as? JsonObject ?: return@mapNotNull null
                    ContextCategory(
                        key = category.str("key") ?: return@mapNotNull null,
                        label = category.str("label") ?: category.str("key") ?: return@mapNotNull null,
                        tokens = category.long("tokens") ?: 0L,
                        percent = category.float("percent") ?: 0f,
                    )
                }
                _state.update {
                    it.copy(
                        contextBreakdown = ContextBreakdown(
                            totalTokens = data.long("totalTokens") ?: 0L,
                            contextWindow = data.long("contextWindow") ?: 0L,
                            percent = data.float("percent") ?: 0f,
                            autoCompactBuffer = data.long("autoCompactBuffer") ?: 0L,
                            freeTokens = data.long("freeTokens") ?: 0L,
                            categories = categories,
                        ),
                    )
                }
            }.onFailure(::fail)
        }
    }

    fun openBtw() {
        _state.update { it.copy(btw = BtwAsk()) }
    }

    fun askBtw(question: String) {
        val text = question.trim()
        if (text.isEmpty()) {
            openBtw()
            return
        }
        val requestGeneration = ++btwRequestId
        _state.update { it.copy(btw = BtwAsk(question = text, loading = true)) }
        viewModelScope.launch {
            repository.request(timeoutMs = 120_000L) { requestId ->
                RpcCommand.Btw(id = requestId, question = text)
            }.onSuccess { frame ->
                if (requestGeneration != btwRequestId) return@onSuccess
                val data = frame.data as? JsonObject
                _state.update {
                    it.copy(
                        btw = BtwAsk(
                            question = text,
                            answer = data?.str("answer"),
                            usage = data?.get("usage")?.takeIf { usage -> usage !is JsonNull }?.toString(),
                        ),
                    )
                }
            }.onFailure { error ->
                if (requestGeneration != btwRequestId) return@onFailure
                _state.update {
                    it.copy(btw = BtwAsk(question = text, error = error.message ?: "side question failed"))
                }
            }
        }
    }

    fun dismissBtw() {
        btwRequestId += 1
        _state.update { it.copy(btw = null) }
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
                            error = null, providerError = null,
                        )
                    }
                    refresh()
                }
                .onFailure(::fail)
        }
    }

    fun loadModels() {
        _state.update { it.copy(modelsLoading = true) }
        viewModelScope.launch {
            repository.send(RpcCommand.GetAvailableModels())
                .onFailure { error ->
                    _state.update { it.copy(modelsLoading = false) }
                    fail(error)
                }
        }
    }

    fun abort() {
        AragentLog.i(AragentLog.TAG_UI, "ChatViewModel.abort")
        viewModelScope.launch {
            repository.cancelTurn()
                .onSuccess { _state.update { it.copy(retrying = false) } }
                .onFailure(::fail)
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

    fun runBash(command: String, excludeFromContext: Boolean = false) {
        // `sendPrompt` already strips the leading `!`/`!!`; keep the body verbatim
        // so commands that legitimately start with `!` still work.
        val cmd = command.trim()
        if (cmd.isEmpty()) return
        val localId = "bash-${bashSeq++}"
        AragentLog.i(AragentLog.TAG_UI, "ChatViewModel.runBash id=$localId chars=${cmd.length}")
        _state.update { current ->
            current.copy(
                timeline = current.timeline + ChatTimelineItem.BashResult(
                    id = localId,
                    command = cmd,
                    running = true,
                    excludedFromContext = excludeFromContext,
                ),
                bashRunning = true,
                error = null, providerError = null,
            )
        }
        viewModelScope.launch {
            repository.request(timeoutMs = 120_000L) { id ->
                RpcCommand.Bash(
                    id = id,
                    command = cmd,
                    excludeFromContext = excludeFromContext,
                )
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
            "fast" -> {
                val enabled = parseToggle(args, _state.value.fastModeEnabled)
                if (enabled == null) {
                    _state.update { it.copy(notice = "Usage: /fast [on|off]") }
                } else {
                    setFastMode(enabled)
                }
            }
            "retry" -> when (args.lowercase()) {
                "abort", "stop", "cancel" -> abortRetry()
                else -> {
                    val enabled = parseToggle(args, _state.value.autoRetry)
                    if (enabled == null) {
                        _state.update { it.copy(notice = "Usage: /retry [on|off|abort]") }
                    } else {
                        setAutoRetry(enabled)
                    }
                }
            }
            "steer-mode" -> {
                if (args.isBlank()) {
                    _state.update {
                        it.copy(notice = "Steering mode: ${it.steeringMode ?: "default"}")
                    }
                } else {
                    setSteeringMode(args)
                }
            }
            "follow-up-mode" -> {
                if (args.isBlank()) {
                    _state.update {
                        it.copy(notice = "Follow-up mode: ${it.followUpMode ?: "default"}")
                    }
                } else {
                    setFollowUpMode(args)
                }
            }
            "interrupt" -> {
                if (args.isBlank()) {
                    _state.update {
                        it.copy(notice = "Interrupt mode: ${it.interruptMode ?: "default"}")
                    }
                } else {
                    setInterruptMode(args)
                }
            }
            "btw" -> askBtw(args)
            "branch" -> {
                val target = args.trim()
                if (target.isEmpty() || target.equals("list", ignoreCase = true)) {
                    loadBranchMessages()
                } else {
                    val indexed = target.toIntOrNull()?.let { index ->
                        _state.value.branchMessages.getOrNull(index - 1)
                    }
                    when {
                        indexed != null -> branchTo(indexed.entryId)
                        target.toIntOrNull() != null -> _state.update {
                            it.copy(notice = "No branch point at index $target. Run /branch to list")
                        }
                        else -> branchTo(target)
                    }
                }
            }
            "advisor" -> loadAdvisorStatus()
            "cycle-model" -> cycleModel()
            "cycle-thinking" -> cycleThinkingLevel()
            "fork" -> forkSession()
            "tree" -> openSessionTree()
            "mcp" -> openInspector(InspectorSection.MCP)
            "skills" -> openInspector(InspectorSection.SKILLS)
            "memory" -> openInspector(InspectorSection.MEMORY)
            "context", "usage" -> openStatsAndUsage()
            "inspector" -> openInspector(InspectorSection.MCP)
            "model" -> {
                if (args.isBlank()) {
                    val current = _state.value.currentModel
                    _state.update {
                        it.copy(
                            notice = current?.let { model -> "Model: $model" }
                                ?: "No model selected. Open the model picker to choose one.",
                        )
                    }
                } else if ('/' in args) {
                    selectModel(
                        provider = args.substringBefore('/').trim(),
                        modelId = args.substringAfter('/').trim(),
                    )
                } else {
                    _state.update { it.copy(notice = "Usage: /model <provider>/<model>") }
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
    fun slashSuggestions(input: String): List<ChatSlashCommand> =
        buildSlashSuggestions(input, _state.value)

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

    fun setFastMode(enabled: Boolean) {
        viewModelScope.launch {
            repository.request(timeoutMs = 15_000L) { id ->
                RpcCommand.SetFastMode(id = id, enabled = enabled)
            }
                .onSuccess { frame ->
                    val data = frame.data as? JsonObject
                    val resolved = data?.bool("enabled") ?: enabled
                    val active = data?.bool("active") ?: false
                    _state.update {
                        it.copy(
                            fastModeEnabled = resolved,
                            fastModeActive = active,
                            notice = "Fast mode ${if (resolved) "enabled" else "disabled"}",
                        )
                    }
                }
                .onFailure(::fail)
        }
    }

    fun setAutoRetry(enabled: Boolean) {
        viewModelScope.launch {
            repository.send(RpcCommand.SetAutoRetry(enabled = enabled))
                .onSuccess {
                    _state.update {
                        it.copy(
                            autoRetry = enabled,
                            notice = "Auto-retry ${if (enabled) "enabled" else "disabled"}",
                        )
                    }
                }
                .onFailure(::fail)
        }
    }

    fun abortRetry() {
        viewModelScope.launch {
            repository.send(RpcCommand.AbortRetry())
                .onSuccess {
                    _state.update {
                        it.copy(retrying = false, retryError = null, notice = "Retry aborted")
                    }
                }
                .onFailure(::fail)
        }
    }

    fun cycleModel() {
        viewModelScope.launch {
            repository.request(timeoutMs = 15_000L) { id -> RpcCommand.CycleModel(id = id) }
                .onSuccess { frame ->
                    val dataObj = frame.data as? JsonObject
                    val model = dataObj?.get("model") as? JsonObject
                    val provider = model?.str("provider")
                    val modelId = model?.str("id", "modelId")
                    val hasThinking = dataObj?.containsKey("thinkingLevel") == true
                    val label = if (provider != null && modelId != null) {
                        "$provider/$modelId"
                    } else {
                        null
                    }
                    _state.update {
                        it.copy(
                            currentModel = label ?: it.currentModel,
                            thinkingLevel = if (label != null && hasThinking) {
                                dataObj?.str("thinkingLevel")
                            } else {
                                it.thinkingLevel
                            },
                            notice = label?.let { value -> "Model: $value" }
                                ?: "No other model available",
                        )
                    }
                }
                .onFailure(::fail)
        }
    }

    fun cycleThinkingLevel() {
        viewModelScope.launch {
            repository.request(timeoutMs = 15_000L) { id ->
                RpcCommand.CycleThinkingLevel(id = id)
            }
                .onSuccess { frame ->
                    val level = (frame.data as? JsonObject)?.str("level")
                    _state.update {
                        it.copy(
                            thinkingLevel = level ?: it.thinkingLevel,
                            notice = level?.let { value -> "Thinking level: $value" }
                                ?: "No thinking levels available",
                        )
                    }
                }
                .onFailure(::fail)
        }
    }

    fun setSteeringMode(mode: String) {
        val resolved = queueMode(mode)
        if (resolved == null) {
            _state.update { it.copy(notice = "Usage: /steer-mode all|one-at-a-time") }
            return
        }
        viewModelScope.launch {
            repository.send(RpcCommand.SetSteeringMode(mode = resolved))
                .onSuccess {
                    _state.update {
                        it.copy(steeringMode = resolved, notice = "Steering mode: $resolved")
                    }
                }
                .onFailure(::fail)
        }
    }

    fun setFollowUpMode(mode: String) {
        val resolved = queueMode(mode)
        if (resolved == null) {
            _state.update { it.copy(notice = "Usage: /follow-up-mode all|one-at-a-time") }
            return
        }
        viewModelScope.launch {
            repository.send(RpcCommand.SetFollowUpMode(mode = resolved))
                .onSuccess {
                    _state.update {
                        it.copy(followUpMode = resolved, notice = "Follow-up mode: $resolved")
                    }
                }
                .onFailure(::fail)
        }
    }

    fun setInterruptMode(mode: String) {
        val resolved = when (val raw = mode.trim().lowercase()) {
            "immediate", "now" -> "immediate"
            "wait", "after" -> "wait"
            else -> null
        }
        if (resolved == null) {
            _state.update { it.copy(notice = "Usage: /interrupt immediate|wait") }
            return
        }
        viewModelScope.launch {
            repository.send(RpcCommand.SetInterruptMode(mode = resolved))
                .onSuccess {
                    _state.update {
                        it.copy(interruptMode = resolved, notice = "Interrupt mode: $resolved")
                    }
                }
                .onFailure(::fail)
        }
    }

    fun loadAdvisorStatus() {
        viewModelScope.launch {
            repository.request(timeoutMs = 15_000L) { id ->
                RpcCommand.GetAdvisorStatus(id = id)
            }
                .onSuccess { frame ->
                    val data = frame.data as? JsonObject
                    val configured = data?.bool("configured") ?: false
                    val status = data?.str("status")
                    _state.update {
                        it.copy(
                            advisorConfigured = configured,
                            advisorStatus = status,
                            notice = when {
                                !configured -> "Advisor not configured"
                                status != null -> "Advisor: ${status.take(120)}"
                                else -> "Advisor configured"
                            },
                        )
                    }
                }
                .onFailure(::fail)
        }
    }

    fun loadBranchMessages() {
        viewModelScope.launch {
            repository.request(timeoutMs = 15_000L) { id ->
                RpcCommand.GetBranchMessages(id = id)
            }
                .onSuccess { frame ->
                    val messages = parseBranchMessages(frame.data)
                    _state.update {
                        it.copy(
                            branchMessages = messages,
                            notice = if (messages.isEmpty()) {
                                "No branch points available"
                            } else {
                                "${messages.size} branch points loaded"
                            },
                        )
                    }
                }
                .onFailure(::fail)
        }
    }

    /**
     * Branches from a displayed message. UI message ids can be synthetic, so
     * prefer a real entry id, then fall back to the matching user text and
     * occurrence order. If no branch point matches, ask the user to pick one
     * instead of sending an invalid id.
     */
    fun branchFromMessage(message: ChatMessage) {
        val generation = branchGeneration
        val requestedSession = _state.value.sessionId
        viewModelScope.launch {
            repository.request(timeoutMs = 15_000L) { id ->
                RpcCommand.GetBranchMessages(id = id)
            }
                .onSuccess { frame ->
                    if (generation != branchGeneration || requestedSession != _state.value.sessionId) {
                        return@onSuccess
                    }
                    val points = parseBranchMessages(frame.data)
                    _state.update { it.copy(branchMessages = points) }
                    val matched = matchBranchPoint(points, message)
                    if (matched != null) {
                        branchTo(matched.entryId)
                    } else {
                        _state.update {
                            it.copy(
                                branchPickerRequested = true,
                                notice = "Choose a branch point",
                            )
                        }
                    }
                }
                .onFailure(::fail)
        }
    }

    private fun matchBranchPoint(
        points: List<BranchMessage>,
        message: ChatMessage,
    ): BranchMessage? {
        points.firstOrNull { it.entryId == message.id }?.let { return it }
        val text = message.text.trim()
        if (text.isEmpty() || message.role != "user") return null
        val messages = _state.value.messages
        val targetIndex = messages.indexOfFirst { it.id == message.id }
        val occurrence = if (targetIndex >= 0) {
            messages.take(targetIndex + 1)
                .count { it.role == "user" && it.text.trim() == text } - 1
        } else {
            0
        }
        return points
            .filter { it.text.trim() == text }
            .getOrNull(occurrence.coerceAtLeast(0))
    }

    fun branchTo(entryId: String) {
        val id = entryId.trim()
        if (id.isEmpty()) return
        val branchText = _state.value.branchMessages
            .firstOrNull { it.entryId == id }
            ?.text
            .orEmpty()
        viewModelScope.launch {
            repository.request(timeoutMs = 15_000L) { requestId ->
                RpcCommand.Branch(id = requestId, entryId = id)
            }
                .onSuccess {
                    messagesPageEpoch += 1
                    _state.update {
                        it.copy(
                            branchMessages = emptyList(),
                            streaming = false,
                            messagesNextCursor = null,
                            totalMessagesCount = 0,
                            loadingMessagesPage = false,
                            notice = "Branched to selected message",
                            composerDraft = branchText,
                            composerDraftSeq = it.composerDraftSeq + 1,
                        )
                    }
                    refresh()
                }
                .onFailure(::fail)
        }
    }

    /**
     * Requests an append to the composer without sending (e.g. `@path` handoff).
     * The screen owns the live draft, so this must not overwrite it.
     */
    fun insertComposerText(text: String) {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return
        _state.update { state ->
            val pending = state.pendingComposerAppend
            state.copy(
                pendingComposerAppend = if (pending.isNullOrBlank()) {
                    trimmed
                } else {
                    "$pending $trimmed"
                },
            )
        }
    }

    fun consumePendingComposerAppend() {
        _state.update { it.copy(pendingComposerAppend = null) }
    }

    fun consumeBranchPickerRequest() {
        _state.update { it.copy(branchPickerRequested = false) }
    }

    /** Refreshes the subagent list shown by the Subagents Hub. */
    fun loadSubagents() {
        viewModelScope.launch {
            repository.send(RpcCommand.GetSubagents()).onFailure(::fail)
        }
    }

    /** Refreshes MCP servers, skills, context files and memory counts. */
    fun loadInspector() {
        // Optional until the native handler ships: never surface a send failure.
        viewModelScope.launch {
            repository.send(RpcCommand.GetInspector())
        }
    }

    /** Asks the screen to open Settings on [section] and refreshes its data. */
    fun openInspector(section: InspectorSection) {
        _state.update {
            it.copy(pendingInspectorSection = section, notice = null)
        }
        loadInspector()
    }

    fun consumeInspectorRequest() {
        _state.update { it.copy(pendingInspectorSection = null) }
    }

    /** Opens the `/tree` sheet and asks the runtime for the branch tree. */
    fun openSessionTree() {
        _state.update {
            it.copy(sessionTreeRequested = true, sessionTreeLoading = true)
        }
        loadSessionTree()
    }

    fun loadSessionTree() {
        _state.update { it.copy(sessionTreeLoading = true) }
        sessionTreeTimeout?.cancel()
        sessionTreeTimeout = viewModelScope.launch {
            delay(SESSION_TREE_TIMEOUT_MS)
            _state.update { current ->
                if (current.sessionTreeLoading) {
                    current.copy(sessionTreeLoading = false)
                } else {
                    current
                }
            }
        }
        viewModelScope.launch {
            repository.send(RpcCommand.GetSessionTree()).onFailure {
                sessionTreeTimeout?.cancel()
                _state.update { it.copy(sessionTreeLoading = false) }
            }
        }
    }

    fun consumeSessionTreeRequest() {
        _state.update { it.copy(sessionTreeRequested = false) }
    }

    /** Refreshes stats plus context breakdown, then opens the stats sheet. */
    fun openStatsAndUsage() {
        _state.update { it.copy(statsSheetRequested = true) }
        loadStats()
        loadContextBreakdown()
    }

    fun consumeStatsSheetRequest() {
        _state.update { it.copy(statsSheetRequested = false) }
    }

    /** Clones the active session, or the branch entry [entryId] when provided. */
    fun forkSession(entryId: String? = null) {
        viewModelScope.launch {
            repository.send(RpcCommand.Fork(entryId = entryId))
                .onSuccess {
                    _state.update { it.copy(notice = "Forking session…") }
                }
                .onFailure(::fail)
        }
    }

    /** Starts the MCP OAuth/login flow for [serverName]. */
    fun mcpLogin(serverName: String) {
        performMcpAction(serverName) { requestId, name ->
            RpcCommand.McpLogin(id = requestId, serverName = name)
        }
    }

    /** Clears stored credentials for [serverName]. */
    fun mcpLogout(serverName: String) {
        performMcpAction(serverName) { requestId, name ->
            RpcCommand.McpLogout(id = requestId, serverName = name)
        }
    }

    private fun performMcpAction(
        serverName: String,
        build: (String, String) -> RpcCommand,
    ) {
        val name = serverName.trim()
        if (name.isEmpty()) return
        val requestId = "mcp-${mcpRequestSeq++}"
        mcpPendingRequests[requestId] = name
        _state.update {
            it.copy(
                mcpBusyServers = it.mcpBusyServers + name,
                mcpErrors = it.mcpErrors - name,
            )
        }
        viewModelScope.launch {
            repository.send(build(requestId, name)).onFailure { error ->
                completeMcpAction(
                    requestId = requestId,
                    serverName = name,
                    error = error.message ?: "MCP action failed",
                )
            }
        }
    }

    /** Resolves the MCP server a response belongs to (request id first, then payload). */
    private fun mcpServerFor(frame: RpcFrame): String? =
        frame.id?.let { mcpPendingRequests[it] }
            ?: (frame.data as? JsonObject)?.str("serverName", "server_name", "server", "name")
            ?: (frame.result as? JsonObject)?.str("serverName", "server_name", "server", "name")

    /** Clears one server's busy flag and records/removes its error. */
    private fun completeMcpAction(
        requestId: String?,
        serverName: String?,
        error: String? = null,
    ) {
        val resolved = serverName ?: requestId?.let { mcpPendingRequests[it] }
        requestId?.let { mcpPendingRequests.remove(it) }
        _state.update { current ->
            val name = resolved ?: current.mcpBusyServers.singleOrNull() ?: return@update current
            current.copy(
                mcpBusyServers = current.mcpBusyServers - name,
                mcpErrors = if (error == null) {
                    current.mcpErrors - name
                } else {
                    current.mcpErrors + (name to error)
                },
            )
        }
    }

    fun openSubagentTranscript(subagentId: String) {
        val id = subagentId.trim()
        if (id.isEmpty()) return
        _state.update { it.copy(subagentTranscriptLoading = true) }
        viewModelScope.launch {
            repository.request(timeoutMs = 30_000L) { requestId ->
                RpcCommand.GetSubagentMessages(
                    id = requestId,
                    subagentId = id,
                    fromByte = 0L,
                )
            }
                .onSuccess { frame ->
                    val data = frame.data as? JsonObject
                    val messages = ((data?.get("messages") as? JsonArray) ?: emptyList()).mapNotNull { element ->
                        toMessageWithTools(element)?.toChatMessage()
                    }
                    _state.update {
                        it.copy(
                            subagentTranscript = SubagentTranscript(
                                subagentId = id,
                                sessionFile = data?.str("sessionFile") ?: id,
                                nextByte = data?.long("nextByte") ?: 0L,
                                reset = data?.bool("reset") ?: false,
                                messages = messages,
                            ),
                            subagentTranscriptLoading = false,
                        )
                    }
                }
                .onFailure { error ->
                    _state.update { it.copy(subagentTranscriptLoading = false) }
                    fail(error)
                }
        }
    }

    fun closeSubagentTranscript() {
        _state.update { it.copy(subagentTranscript = null, subagentTranscriptLoading = false) }
    }

    fun dismissOpenUrl() {
        _state.update { it.copy(pendingOpenUrl = null) }
    }

    fun compactNow(customInstructions: String? = null) {
        invalidateMessagesPaging()
        _state.update { it.copy(compacting = true, error = null, providerError = null) }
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

    /**
     * Loads one messages page. A null [cursor] starts paging and replaces the
     * timeline with the first page; later cursors append deduplicated pages.
     * The snapshot from [refresh] stays the normal source until this is called.
     */
    fun loadMessagesPage(cursor: String? = null) {
        val current = _state.value
        if (current.loadingMessagesPage || current.streaming || current.compacting) return
        val requestCursor = cursor?.trim()?.takeIf { it.isNotEmpty() }
        val requestEpoch = messagesPageEpoch
        _state.update { it.copy(loadingMessagesPage = true) }
        viewModelScope.launch {
            repository.request(timeoutMs = 20_000L) { id ->
                RpcCommand.GetMessagesPage(id = id, cursor = requestCursor)
            }
                .onSuccess { frame ->
                    if (requestEpoch != messagesPageEpoch) return@onSuccess
                    val current = _state.value
                    if (current.streaming || current.compacting) {
                        _state.update { it.copy(loadingMessagesPage = false) }
                        return@onSuccess
                    }
                    applyMessagesPage(frame.data, replace = requestCursor == null)
                }
                .onFailure { error ->
                    if (requestEpoch != messagesPageEpoch) {
                        // A newer turn/session owns the timeline; only surface
                        // transient busy feedback.
                        if (error.message.orEmpty().contains("session_busy", ignoreCase = true)) {
                            fail(error)
                        }
                        return@onFailure
                    }
                    val stale = error.message.orEmpty().contains("stale", ignoreCase = true)
                    if (stale) {
                        _state.update {
                            it.copy(messagesNextCursor = null, loadingMessagesPage = false)
                        }
                        refresh()
                    } else {
                        // Keep the cursor so the user can retry the same page.
                        _state.update { it.copy(loadingMessagesPage = false) }
                        fail(error)
                    }
                }
        }
    }

    fun loadNextMessagesPage() {
        val cursor = _state.value.messagesNextCursor ?: return
        loadMessagesPage(cursor)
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
        _state.update { it.copy(error = null, providerError = null) }
    }

    fun dismissNotice() {
        _state.update { it.copy(notice = null) }
    }

    private fun dismissErrorBanner() {
        val errorId = _state.value.activeTurnError()?.id ?: return
        _state.update { it.copy(errorBannerDismissedFor = errorId) }
    }

    private fun recordPrompt(text: String) {
        val prompt = text.trim()
        if (prompt.isEmpty()) return
        _state.update {
            it.copy(promptHistory = (listOf(prompt) + it.promptHistory).distinct().take(50))
        }
    }

    private fun applyQueue(data: JsonObject?) {
        if (data == null) return
        val steering = parseStringList(data["steering"])
        val followUp = parseStringList(data["followUp"])
        _state.update {
            it.copy(
                queuedSteering = steering,
                queuedFollowUp = followUp,
                queuedCount = data.int("queuedMessageCount") ?: (steering.size + followUp.size),
            )
        }
    }

    private fun parseStringList(element: JsonElement?): List<String> =
        (element as? JsonArray).orEmpty().mapNotNull { item ->
            (item as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
        }

    private fun newSession() {
        btwRequestId += 1
        viewModelScope.launch {
            repository.send(RpcCommand.NewSession())
                .onSuccess {
                    hasToolTodoPhases = false
                    messagesPageEpoch += 1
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
                            sessionTree = emptyList(),
                            sessionTreeLoading = false,
                            sessionTreeRequested = false,
                            exportedHtmlPath = null,
                            queuedCount = 0,
                            pendingImages = emptyList(),
                            messagesNextCursor = null,
                            totalMessagesCount = 0,
                            loadingMessagesPage = false,
                            notice = "New session started",
                            error = null, providerError = null,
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
                            error = null, providerError = null,
                        )
                    }
                    refresh()
                }
                .onFailure(::fail)
        }
    }

    private fun showHelp() {
        val names = (ChatBuiltinSlashCommands + _state.value.availableCommands)
            .map { "/${it.name.removePrefix("/")}" }
            .distinct()
        _state.update { it.copy(notice = "Commands: ${names.joinToString(" ")}") }
    }

    private fun sendRawUserMessage(message: String) {
        dismissErrorBanner()
        recordPrompt(message)
        echoUserMessage(message)
        viewModelScope.launch {
            repository.send(RpcCommand.Prompt(message = message)).onFailure(::fail)
        }
    }

    private fun echoUserMessage(message: String) {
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
                error = null, providerError = null,
            )
        }
    }

    private fun handleFrame(frame: RpcFrame) {
        when (frame.type) {
            RpcFrameTypes.READY -> {
                messagesPageEpoch += 1
                _state.update {
                    it.copy(
                        ready = true,
                        error = null, providerError = null,
                        messagesNextCursor = null,
                        totalMessagesCount = 0,
                        loadingMessagesPage = false,
                    )
                }
                refresh()
                viewModelScope.launch {
                    _state.update { it.copy(modelsLoading = true) }
                    repository.send(RpcCommand.GetAvailableModels())
                        .onFailure { error ->
                            _state.update { it.copy(modelsLoading = false) }
                            fail(error)
                        }
                }
            }
            RpcFrameTypes.RESPONSE -> {
                if (frame.success == false) {
                    // Page failures are owned by loadMessagesPage; they may be
                    // session_busy and must not end an active turn. Inspector
                    // commands are optional until the native side ships them.
                    when (frame.command) {
                        "get_messages_page" -> Unit
                        "get_inspector" -> Unit
                        "get_available_models" -> {
                            _state.update { it.copy(modelsLoading = false) }
                            failMessage(frame.error ?: "Could not load models")
                        }
                        "get_session_tree" -> _state.update {
                            it.copy(sessionTreeLoading = false)
                        }
                        "mcp_login", "mcp_logout" -> {
                            completeMcpAction(
                                requestId = frame.id,
                                serverName = mcpServerFor(frame),
                                error = frame.error ?: "MCP action failed",
                            )
                        }
                        else -> failMessage(frame.error ?: "command failed")
                    }
                } else {
                    when (frame.command) {
                        "get_available_models" -> applyAvailableModels(frame.data)
                        "get_available_commands" -> applyAvailableCommands(frame.data)
                        "get_subagents" -> applySubagents(frame.data)
                        "get_inspector" -> applyInspector(frame.data ?: frame.result)
                        "get_session_tree" -> applySessionTree(frame.data ?: frame.result)
                        "mcp_login", "mcp_logout" -> {
                            completeMcpAction(
                                requestId = frame.id,
                                serverName = mcpServerFor(frame),
                            )
                            if (frame.command == "mcp_login") {
                                val authUrl = frame.launchUrl
                                    ?: frame.url
                                    ?: (frame.data as? JsonObject)?.str("authUrl", "auth_url", "url")
                                if (authUrl != null && isSafeHttpsUrl(authUrl)) {
                                    _state.update { it.copy(pendingOpenUrl = authUrl) }
                                }
                            }
                            loadInspector()
                        }
                    }
                    if (frame.command in SESSION_TRANSITION_COMMANDS) {
                        branchGeneration += 1
                        _state.update {
                            it.copy(
                                branchMessages = emptyList(),
                                branchPickerRequested = false,
                            )
                        }
                        refresh()
                    }
                }
            }
            RpcFrameTypes.AGENT_START -> invalidateMessagesPaging()
            RpcFrameTypes.MESSAGE_START -> {
                invalidateMessagesPaging()
                frame.message?.let { upsertMessage(it, streaming = true) }
            }
            RpcFrameTypes.MESSAGE_UPDATE -> handleMessageUpdate(frame)
            RpcFrameTypes.MESSAGE_END -> frame.message?.let { upsertMessage(it, streaming = false) }
            RpcFrameTypes.AGENT_END -> {
                val openTodos = _state.value.todoPhases
                    .flatMap { it.tasks }
                    .count { task -> task.status !in setOf("completed", "abandoned", "dropped") }
                _state.update {
                    it.copy(
                        streaming = false,
                        todoReminder = if (openTodos > 0) {
                            "$openTodos todo task${if (openTodos == 1) "" else "s"} still open"
                        } else {
                            null
                        },
                    )
                }
                if (_state.value.queuedCount > 0 ||
                    _state.value.queuedSteering.isNotEmpty() ||
                    _state.value.queuedFollowUp.isNotEmpty()
                ) {
                    refreshQueue()
                }
            }
            RpcFrameTypes.TOOL_START -> startTool(frame)
            RpcFrameTypes.TOOL_UPDATE -> updateTool(frame)
            RpcFrameTypes.TOOL_END -> endTool(frame)
            RpcFrameTypes.EXTENSION_UI_REQUEST -> handleUiFrame(frame)
            RpcFrameTypes.AUTO_COMPACTION_START -> _state.update {
                it.copy(
                    compacting = true,
                    notice = "Compacting context…",
                    compactionCard = CompactionCard(
                        action = frame.action ?: it.compactionCard?.action ?: "compact",
                        tokensBefore = it.compactionCard?.tokensBefore ?: 0L,
                        pending = true,
                    ),
                )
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
                val result = frame.result as? JsonObject ?: frame.data as? JsonObject
                _state.update {
                    it.copy(
                        compacting = false,
                        notice = failure?.let { error -> "Compaction failed: $error" }
                            ?: "Context compacted",
                        compactionCard = CompactionCard(
                            action = frame.action ?: it.compactionCard?.action ?: "compact",
                            tokensBefore = result?.long("tokensBefore")
                                ?: it.compactionCard?.tokensBefore
                                ?: 0L,
                            summary = result?.str("summary"),
                            error = failure,
                            pending = false,
                        ),
                    )
                }
            }
            RpcFrameTypes.AUTO_RETRY_START -> {
                val text = frame.errorMessage ?: frameText(frame.message) ?: "Retrying request…"
                _state.update {
                    it.copy(
                        retrying = true,
                        retryAttempt = frame.attempt ?: it.retryAttempt,
                        retryMaxAttempts = frame.maxAttempts ?: it.retryMaxAttempts,
                        retryError = frame.errorMessage ?: it.retryError,
                        notice = text,
                    )
                }
            }
            RpcFrameTypes.AUTO_RETRY_END -> {
                val text = frame.finalError
                    ?: frame.errorMessage
                    ?: frame.error
                    ?: frameText(frame.message)
                    ?: if (frame.success == false) "Retry failed" else null
                _state.update {
                    it.copy(
                        retrying = false,
                        retryAttempt = frame.attempt ?: it.retryAttempt,
                        retryError = if (frame.success == true) {
                            null
                        } else {
                            text ?: it.retryError
                        },
                        notice = text ?: "Retry finished",
                    )
                }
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
        _state.update { current ->
            current.copy(
                availableModels = if (models.isNotEmpty()) models else current.availableModels,
                modelsLoading = false,
            )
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
            val provider = obj.str("provider", "owned_by") ?: return@mapNotNull null
            val id = obj.str("id", "modelId") ?: return@mapNotNull null
            ChatModelOption(
                provider = provider,
                modelId = id,
                displayName = obj.str("display_name", "displayName", "name").orEmpty(),
                reasoning = obj.bool("reasoning")
                    ?: (obj["capabilities"] as? JsonObject)?.bool("reasoning"),
                inputModalities = parseModalities(obj),
                contextWindow = obj.long(
                    "context_window",
                    "context_length",
                    "contextWindow",
                    "max_context_length",
                ),
                maxOutputTokens = obj.long(
                    "max_output_tokens",
                    "max_tokens",
                    "max_completion_tokens",
                ),
                cost = parseModelCost(obj),
            )
        }
    }

    private fun parseModalities(obj: JsonObject): List<String> {
        val element = obj["input"] ?: obj["input_modalities"] ?: obj["modalities"]
            ?: (obj["capabilities"] as? JsonObject)?.get("input")
        val items = when (element) {
            is JsonArray -> element.mapNotNull { (it as? JsonPrimitive)?.contentOrNull }
            is JsonPrimitive -> element.contentOrNull?.split(',').orEmpty()
            else -> emptyList()
        }
        val modalities = items.map { it.trim() }.filter { it.isNotEmpty() }
        if (modalities.isNotEmpty()) return modalities
        val vision = (obj["capabilities"] as? JsonObject)?.bool("vision")
        return if (vision == true) listOf("image") else emptyList()
    }

    private fun parseModelCost(obj: JsonObject): ChatModelCost? {
        val block = (obj["cost"] as? JsonObject) ?: (obj["pricing"] as? JsonObject)
            ?: return null
        fun rate(vararg keys: String): Double? = keys.firstNotNullOfOrNull { key ->
            val primitive = block[key] as? JsonPrimitive ?: return@firstNotNullOfOrNull null
            val value = primitive.doubleOrNull
                ?: primitive.contentOrNull?.trim()?.toDoubleOrNull()
            value?.takeIf { it.isFinite() && it >= 0.0 }
        }
        val cost = ChatModelCost(
            input = rate("input", "prompt"),
            output = rate("output", "completion"),
            cacheRead = rate("cache_read", "cacheRead", "cache_read_tokens"),
            cacheWrite = rate("cache_write", "cacheWrite", "cache_write_tokens"),
        )
        return if (cost.input == null && cost.output == null &&
            cost.cacheRead == null && cost.cacheWrite == null
        ) {
            null
        } else {
            cost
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

    private fun applyInspector(data: JsonElement?) {
        _state.update { it.copy(inspector = parseInspectorSnapshot(data)) }
    }

    private fun applySessionTree(data: JsonElement?) {
        sessionTreeTimeout?.cancel()
        _state.update {
            it.copy(
                sessionTree = parseSessionTree(data),
                sessionTreeLoading = false,
            )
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
            "open_url" -> {
                val url = (frame.url ?: frame.launchUrl)?.trim()
                if (!url.isNullOrEmpty() && url.startsWith("https://", ignoreCase = true)) {
                    _state.update { it.copy(pendingOpenUrl = url) }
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
            val message = parsed.toChatMessage(streaming = streaming)
            val streamingIndex = timeline.indexOfLast {
                it is ChatTimelineItem.Message && it.message.streaming
            }
            val shouldRenderMessage = message.text.isNotEmpty() ||
                message.thinking.isNotEmpty() ||
                (streaming && message.role != "custom")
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
                            item.tool.copy(output = output, running = false, isError = isError, finishedAt = System.currentTimeMillis()),
                        )
                    } else {
                        item
                    }
                },
            )
        }
        if (obj.str("toolName") == "todo") {
            val phases = (obj["details"] as? JsonObject)?.get("phases")
            parseTodoPhases(phases)?.let { parsed ->
                hasToolTodoPhases = true
                _state.update { it.copy(todoPhases = parsed) }
            }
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
            startedAt = System.currentTimeMillis(),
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
        if (frame.toolName == "todo") {
            val phases = ((result as? JsonObject)?.get("details") as? JsonObject)?.get("phases")
            parseTodoPhases(phases)?.let { parsed ->
                hasToolTodoPhases = true
                _state.update { it.copy(todoPhases = parsed) }
            }
        }
    }

    private fun applyMessagesPage(data: JsonElement?, replace: Boolean) {
        val obj = data as? JsonObject
        val array = when (data) {
            is JsonArray -> data
            is JsonObject -> data["messages"] as? JsonArray
            else -> null
        }
        if (array == null) {
            _state.update {
                it.copy(messagesNextCursor = null, loadingMessagesPage = false)
            }
            return
        }
        _state.update { current ->
            val timeline = if (replace) {
                mutableListOf<ChatTimelineItem>()
            } else {
                current.timeline.toMutableList()
            }
            val seenMessages = timeline.mapNotNullTo(mutableSetOf()) {
                (it as? ChatTimelineItem.Message)?.message?.id
            }
            val seenTools = timeline.mapNotNullTo(mutableSetOf()) {
                (it as? ChatTimelineItem.Tool)?.tool?.id
            }
            for (raw in array) {
                val element = raw as? JsonObject ?: continue
                val role = element.str("role") ?: continue
                if (role == "toolResult") {
                    val callId = element.str("toolCallId") ?: continue
                    val output = element["content"]?.textContent().orEmpty()
                    val isError = element.bool("isError") ?: false
                    val index = timeline.indexOfLast {
                        it is ChatTimelineItem.Tool && it.tool.id == callId
                    }
                    if (index >= 0) {
                        val tool = (timeline[index] as ChatTimelineItem.Tool).tool
                        timeline[index] = ChatTimelineItem.Tool(
                            tool.copy(output = output, running = false, isError = isError),
                        )
                    }
                    continue
                }
                val parsed = toMessageWithTools(element) ?: continue
                if (
                    (parsed.text.isNotEmpty() || parsed.thinking.isNotEmpty()) &&
                    seenMessages.add(parsed.id)
                ) {
                    timeline += ChatTimelineItem.Message(parsed.toChatMessage())
                }
                parsed.toolCalls.forEach { tool ->
                    if (seenTools.add(tool.id)) {
                        timeline += ChatTimelineItem.Tool(tool)
                    }
                }
            }
            current.copy(
                timeline = timeline,
                messagesNextCursor = obj?.str("nextCursor", "next_cursor"),
                totalMessagesCount = obj?.int("totalMessages", "total_messages", "messageCount")
                    ?: current.totalMessagesCount,
                loadingMessagesPage = false,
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
        var snapshotTodoPhases: List<RpcTodoPhase>? = null
        for (raw in array) {
            val obj = raw as? JsonObject ?: continue
            val role = obj["role"]?.jsonPrimitive?.contentOrNull ?: continue
            if (role == "toolResult") {
                val callId = obj["toolCallId"]?.jsonPrimitive?.contentOrNull ?: continue
                val output = obj["content"]?.textContent().orEmpty()
                val isError = obj["isError"]?.jsonPrimitive?.booleanOrNull ?: false
                if (obj.str("toolName") == "todo") {
                    val phases = (obj["details"] as? JsonObject)?.get("phases")
                    parseTodoPhases(phases)?.let { snapshotTodoPhases = it }
                }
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
                rebuilt += ChatTimelineItem.Message(parsed.toChatMessage())
            }
            for (tool in parsed.toolCalls) {
                rebuilt += ChatTimelineItem.Tool(tool)
            }
        }
        hasToolTodoPhases = snapshotTodoPhases != null
        _state.update {
            it.copy(
                timeline = rebuilt,
                todoPhases = snapshotTodoPhases ?: emptyList(),
            )
        }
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
        val todoPhases = parseTodoPhases(objectValue["todoPhases"])
        val fastModeEnabled = objectValue.bool("fastModeEnabled")
        val fastModeActive = objectValue.bool("fastModeActive")
        val tokensPerSecond = objectValue.double("tokensPerSecond")
        val steeringMode = objectValue.str("steeringMode")
        val followUpMode = objectValue.str("followUpMode")
        val interruptMode = objectValue.str("interruptMode")
        val sessionId = objectValue.str("sessionId") ?: objectValue.str("sessionFile")
        val previousSession = _state.value.sessionId
        val sessionChanged = sessionId != null &&
            previousSession != null &&
            previousSession != sessionId
        if (sessionChanged) branchGeneration += 1
        _state.update {
            it.copy(
                sessionId = sessionId ?: it.sessionId,
                branchMessages = if (sessionChanged) emptyList() else it.branchMessages,
                branchPickerRequested = if (sessionChanged) false else it.branchPickerRequested,
                streaming = streaming,
                currentModel = modelLabel ?: it.currentModel,
                thinkingLevel = thinkingLevel ?: it.thinkingLevel,
                contextUsage = contextUsage ?: it.contextUsage,
                compacting = compacting ?: it.compacting,
                autoCompaction = autoCompaction ?: it.autoCompaction,
                queuedCount = queuedCount ?: it.queuedCount,
                subagentSubscription = subagentSubscription ?: it.subagentSubscription,
                todoPhases = if (!hasToolTodoPhases) {
                    todoPhases ?: it.todoPhases
                } else {
                    it.todoPhases
                },
                fastModeEnabled = fastModeEnabled ?: it.fastModeEnabled,
                fastModeActive = fastModeActive ?: it.fastModeActive,
                tokensPerSecond = tokensPerSecond ?: it.tokensPerSecond,
                steeringMode = steeringMode ?: it.steeringMode,
                followUpMode = followUpMode ?: it.followUpMode,
                interruptMode = interruptMode ?: it.interruptMode,
                queuedSteering = parseStringList(objectValue["queuedSteering"])
                    .ifEmpty { it.queuedSteering },
                queuedFollowUp = parseStringList(objectValue["queuedFollowUp"])
                    .ifEmpty { it.queuedFollowUp },
            )
        }
    }

    private fun parseTodoPhases(element: JsonElement?): List<RpcTodoPhase>? {
        val array = when (element) {
            is JsonArray -> element
            is JsonObject -> element["phases"] as? JsonArray
            else -> null
        } ?: return null
        return array.mapNotNull { raw ->
            val phase = raw as? JsonObject ?: return@mapNotNull null
            val name = phase.str("name") ?: return@mapNotNull null
            val tasks = (phase["tasks"] as? JsonArray).orEmpty().mapNotNull { rawTask ->
                val task = rawTask as? JsonObject ?: return@mapNotNull null
                val content = task.str("content") ?: return@mapNotNull null
                RpcTodoItem(
                    content = content,
                    status = task.str("status") ?: "pending",
                    blocker = task.str("blocker"),
                )
            }
            RpcTodoPhase(name = name, tasks = tasks)
        }
    }

    private fun parseBranchMessages(element: JsonElement?): List<BranchMessage> {
        val array = when (element) {
            is JsonArray -> element
            is JsonObject -> element["messages"] as? JsonArray
            else -> null
        } ?: return emptyList()
        return array.mapNotNull { raw ->
            val entry = raw as? JsonObject ?: return@mapNotNull null
            val entryId = entry.str("entryId", "id") ?: return@mapNotNull null
            BranchMessage(entryId = entryId, text = entry.str("text", "message") ?: "")
        }
    }

    private fun queueMode(value: String): String? = when (value.trim().lowercase()) {
        "all" -> "all"
        "one-at-a-time", "one", "oneatatime" -> "one-at-a-time"
        else -> null
    }

    private fun parseToggle(args: String, current: Boolean): Boolean? =
        when (args.trim().lowercase()) {
            "" -> !current
            "on", "true", "1", "enable", "enabled" -> true
            "off", "false", "0", "disable", "disabled" -> false
            else -> null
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
        val customType: String? = null,
        val tokensIn: Long? = null,
        val tokensOut: Long? = null,
        val cacheRead: Long? = null,
        val cacheWrite: Long? = null,
        val durationMs: Long? = null,
        val tokensPerSecond: Double? = null,
        val ttftMs: Long? = null,
        val cost: Double? = null,
        val premiumRequests: Long? = null,
        val stopReason: String? = null,
        val errorMessage: String? = null,
    ) {
        fun toChatMessage(streaming: Boolean = false): ChatMessage = ChatMessage(
            id = id,
            role = role,
            text = text,
            thinking = thinking,
            streaming = streaming,
            customType = customType,
            tokensIn = tokensIn,
            tokensOut = tokensOut,
            cacheRead = cacheRead,
            cacheWrite = cacheWrite,
            durationMs = durationMs,
            tokensPerSecond = tokensPerSecond,
            ttftMs = ttftMs,
            cost = cost,
            premiumRequests = premiumRequests,
            stopReason = stopReason,
            errorMessage = errorMessage,
        )
    }

    private fun toMessageWithTools(element: JsonElement): ParsedMessage? {
        val objectValue = element as? JsonObject ?: return null
        val role = objectValue["role"]?.jsonPrimitive?.contentOrNull ?: return null
        val content = objectValue["content"]
        val text = content?.textContent().orEmpty()
        val thinking = content?.thinkingContent().orEmpty()
        val customType = objectValue["customType"]?.jsonPrimitive?.contentOrNull
        val stopReason = objectValue.str("stopReason", "stop_reason")
        val errorMessage = objectValue.str("errorMessage", "error_message")
        val timestamp = objectValue["timestamp"]?.jsonPrimitive?.contentOrNull
        val id = objectValue["id"]?.jsonPrimitive?.contentOrNull
            ?: "message-$role-${timestamp ?: (text + thinking).hashCode()}"
        val usage = objectValue["usage"] as? JsonObject
        val tokensIn = usage?.long("input", "inputTokens", "promptTokens")
        val tokensOut = usage?.long("output", "outputTokens", "completionTokens")
        val cacheRead = usage?.long("cacheRead", "cache_read", "cacheReadTokens")
        val cacheWrite = usage?.long("cacheWrite", "cache_write", "cacheWriteTokens")
        val durationMs = objectValue.long("durationMs", "elapsedMs", "duration")
            ?: usage?.long("durationMs", "duration_ms", "elapsedMs", "duration")
        val ttftMs = usage?.long("ttftMs", "ttft_ms", "ttft")
            ?: objectValue.long("ttftMs", "ttft_ms", "ttft")
        val cost = usage?.double("cost") ?: objectValue.double("cost")
        val premiumRequests = usage?.long("premiumRequests", "premium_requests")
            ?: objectValue.long("premiumRequests", "premium_requests")
        val tokensPerSecond = objectValue.double("tokensPerSecond")
            ?: usage?.double("tokensPerSecond", "tps")
            ?: if (tokensOut != null && durationMs != null && durationMs > 100L) {
                tokensOut * 1000.0 / durationMs
            } else {
                null
            }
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
        return ParsedMessage(
            id = id,
            role = role,
            text = text,
            thinking = thinking,
            toolCalls = toolCalls,
            customType = customType,
            tokensIn = tokensIn,
            tokensOut = tokensOut,
            cacheRead = cacheRead,
            cacheWrite = cacheWrite,
            durationMs = durationMs,
            tokensPerSecond = tokensPerSecond,
            ttftMs = ttftMs,
            cost = cost,
            premiumRequests = premiumRequests,
            stopReason = stopReason,
            errorMessage = errorMessage,
        )
    }

    private fun summarizeToolArgs(toolName: String, args: JsonElement?): String {
        if (args == null || args is JsonNull) return ""
        val patchStyle = toolName.lowercase() in PATCH_TOOL_NAMES
        if (args !is JsonObject) {
            val text = (args as? JsonPrimitive)?.contentOrNull ?: return ""
            return cleanToolArgText(text, extractPatchHeader = patchStyle)
        }
        val preferredKeys = when (toolName.lowercase()) {
            "read", "write", "edit" -> listOf("path", "file", "filePath", "input", "patch")
            "bash", "shell" -> listOf("command", "cmd")
            "grep", "glob" -> listOf("pattern", "path", "query")
            "eval" -> listOf("language", "title")
            "web_search" -> listOf("query")
            "web_fetch" -> listOf("url")
            else -> listOf("path", "command", "pattern", "query", "title", "url")
        }
        for (key in preferredKeys) {
            val value = (args[key] as? JsonPrimitive)?.contentOrNull?.trim()
            if (!value.isNullOrEmpty()) {
                return cleanToolArgText(value, extractPatchHeader = patchStyle)
            }
        }
        return args.entries.firstOrNull()?.let { (key, value) ->
            val text = (value as? JsonPrimitive)?.contentOrNull ?: value.toString()
            "$key: ${cleanToolArgText(text, extractPatchHeader = patchStyle).take(56)}"
        }.orEmpty()
    }

    /**
     * Collapses raw tool arguments onto one line. Patch-style inputs such as
     * `[example.txt#9788]\nPUT ...` keep only the file path.
     */
    private fun cleanToolArgText(raw: String, extractPatchHeader: Boolean = false): String {
        val text = raw.trim()
        if (text.isEmpty()) return ""
        if (extractPatchHeader) {
            val header = LEADING_PATCH_HEADER_REGEX.find(text)
                ?: HASHED_PATCH_HEADER_REGEX.find(text)
            if (header != null) {
                val path = header.groupValues[1].trim()
                if (path.isNotEmpty()) {
                    return path.replace(WHITESPACE_REGEX, " ").take(72)
                }
            }
        }
        return text.replace(WHITESPACE_REGEX, " ").trim().take(72)
    }

    private fun refreshSessionState() {
        viewModelScope.launch {
            repository.state().onSuccess(::applyStateSnapshot).onFailure(::fail)
        }
    }

    /** Invalidates any in-flight messages page when the conversation changes. */
    private fun invalidateMessagesPaging() {
        messagesPageEpoch += 1
        if (_state.value.loadingMessagesPage) {
            _state.update { it.copy(loadingMessagesPage = false) }
        }
    }

    private fun fail(error: Throwable) {
        AragentLog.w(AragentLog.TAG_UI, "ChatViewModel error", error)
        val message = error.message ?: error::class.simpleName ?: "agent error"
        _state.update {
            it.copy(
                error = message,
                providerError = parseProviderError(message, it.currentModel),
            )
        }
    }

    private fun failMessage(message: String) {
        AragentLog.w(AragentLog.TAG_UI, "ChatViewModel error: $message")
        _state.update {
            it.copy(
                streaming = false,
                error = message,
                providerError = parseProviderError(message, it.currentModel),
            )
        }
    }
    private companion object {
        const val MAX_PENDING_IMAGES = 5
        const val SESSION_TREE_TIMEOUT_MS = 4_000L
        val PATCH_TOOL_NAMES = setOf("edit", "apply_patch", "patch")
        val LEADING_PATCH_HEADER_REGEX = Regex("""^\[([^\]\n#]+)(?:#[^\]\n]*)?\]""")
        val HASHED_PATCH_HEADER_REGEX = Regex("""\[([^\]\n#]+)#[^\]\n]*\]""")
        val WHITESPACE_REGEX = Regex("""\s+""")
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
