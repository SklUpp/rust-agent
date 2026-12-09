package dev.aragent.feature.chat

import dev.aragent.core.data.rpc.ExtensionUiRequest
import dev.aragent.core.data.rpc.InspectorSection
import dev.aragent.core.data.rpc.InspectorSnapshot
import dev.aragent.core.data.rpc.RpcTodoPhase
import dev.aragent.core.data.rpc.SessionTreeEntry

data class ChatMessage(
    val id: String,
    val role: String,
    val text: String,
    val thinking: String = "",
    val streaming: Boolean = false,
    val customType: String? = null,
    val tokensIn: Long? = null,
    val tokensOut: Long? = null,
    val cacheRead: Long? = null,
    val cacheWrite: Long? = null,
    val durationMs: Long? = null,
    val tokensPerSecond: Double? = null,
    val stopReason: String? = null,
    val errorMessage: String? = null,
)

data class ToolRun(
    val id: String,
    val name: String,
    val args: String,
    val argsSummary: String = "",
    val output: String = "",
    val running: Boolean = true,
    val isError: Boolean = false,
)

data class ChatModelOption(
    val provider: String,
    val modelId: String,
) {
    val label: String get() = "$provider/$modelId"
}

/** A command exposed by the runtime for the slash-command menu. */
data class ChatSlashCommand(
    val name: String,
    val description: String = "",
    val source: String? = null,
    val trailingHint: String? = null,
)

/** Built-in commands available without asking the runtime. */
val ChatBuiltinSlashCommands: List<ChatSlashCommand> = listOf(
    ChatSlashCommand("new", "Start a new session"),
    ChatSlashCommand("compact", "Compress the conversation context"),
    ChatSlashCommand("thinking", "Set thinking level (off, minimal, low, medium, high)"),
    ChatSlashCommand("model", "Select or show the active model"),
    ChatSlashCommand("stats", "Show session statistics"),
    ChatSlashCommand("export", "Export this session as HTML"),
    ChatSlashCommand("handoff", "Hand off this session to a fresh context"),
    ChatSlashCommand("rename", "Rename this session"),
    ChatSlashCommand("help", "List available commands"),
    ChatSlashCommand("fast", "Toggle fast mode (on/off)"),
    ChatSlashCommand("retry", "Configure auto-retry (on/off/abort)"),
    ChatSlashCommand("steer-mode", "Set steering queue mode (all/one-at-a-time)"),
    ChatSlashCommand("follow-up-mode", "Set follow-up queue mode (all/one-at-a-time)"),
    ChatSlashCommand("interrupt", "Set interrupt mode (immediate/wait)"),
    ChatSlashCommand("branch", "List branch points or branch to an entry"),
    ChatSlashCommand("advisor", "Show advisor status"),
    ChatSlashCommand("btw", "Ask a side question without changing the session"),
    ChatSlashCommand("cycle-model", "Cycle to the next available model"),
    ChatSlashCommand("cycle-thinking", "Cycle to the next thinking level"),
    ChatSlashCommand("fork", "Fork the current session"),
    ChatSlashCommand("tree", "Show the session branch tree"),
    ChatSlashCommand("mcp", "Open MCP servers in the inspector"),
    ChatSlashCommand("skills", "Open skills in the inspector"),
    ChatSlashCommand("memory", "Open memory entries in the inspector"),
    ChatSlashCommand("context", "Show context usage and breakdown"),
    ChatSlashCommand("usage", "Show session usage statistics"),
    ChatSlashCommand("inspector", "Open the runtime inspector"),
)

/** Contextual right-aligned hint for [name], mirroring the current UI state. */
fun slashTrailingHint(name: String, state: ChatUiState): String? =
    when (name.removePrefix("/").lowercase()) {
        "model", "cycle-model" -> state.currentModel
        "thinking", "cycle-thinking" -> state.thinkingLevel
        "fast" -> if (state.fastModeEnabled) "on" else "off"
        "retry" -> if (state.autoRetry) "on" else "off"
        else -> null
    }

/** Built-in plus runtime commands matching [input], with contextual trailing hints. */
fun buildSlashSuggestions(input: String, state: ChatUiState): List<ChatSlashCommand> {
    if (input.contains(' ')) return emptyList()
    val query = input.trim().removePrefix("/").lowercase()
    val seen = mutableSetOf<String>()
    return (ChatBuiltinSlashCommands + state.availableCommands)
        .mapNotNull { command ->
            val name = command.name.removePrefix("/")
            if (!seen.add(name.lowercase())) return@mapNotNull null
            command.copy(
                name = name,
                trailingHint = slashTrailingHint(name, state)
                    ?: command.trailingHint
                    ?: command.source,
            )
        }
        .filter { query.isEmpty() || it.name.lowercase().startsWith(query) }
        .take(8)
}

/** A subagent spawned by the runtime, tracked from subagent_* frames. */
data class SubagentItem(
    val id: String,
    val name: String,
    val status: String = "running",
    val message: String = "",
    val updatedAt: Long = 0L,
) {
    val running: Boolean get() = status == "running"
}

/** A subagent transcript opened via get_subagent_messages. */
data class SubagentTranscript(
    val subagentId: String? = null,
    val sessionFile: String = "",
    val nextByte: Long = 0L,
    val reset: Boolean = false,
    val messages: List<ChatMessage> = emptyList(),
)

/** A user message that can be selected as a branch point. */
data class BranchMessage(
    val entryId: String,
    val text: String,
)

/** Aggregate session statistics returned by get_session_stats. */
data class SessionStatsSummary(
    val totalMessages: Int = 0,
    val userMessages: Int = 0,
    val assistantMessages: Int = 0,
    val toolCalls: Int = 0,
    val tokensIn: Long = 0L,
    val tokensOut: Long = 0L,
    val costUsd: Double = 0.0,
    val durationMs: Long = 0L,
)

/** Context-window usage reported by the runtime. */
data class ContextUsageSummary(
    val usedTokens: Long = 0L,
    val maxTokens: Long = 0L,
    val percent: Float = 0f,
    val message: String = "",
) {
    val fraction: Float
        get() = when {
            percent > 0f -> (percent / 100f).coerceIn(0f, 1f)
            maxTokens > 0L -> (usedTokens.toFloat() / maxTokens.toFloat()).coerceIn(0f, 1f)
            else -> 0f
        }
}

/** One context-window category from `get_context_breakdown`. */
data class ContextCategory(
    val key: String,
    val label: String,
    val tokens: Long = 0L,
    val percent: Float = 0f,
)

/** `get_context_breakdown` view used by the stats sheet. */
data class ContextBreakdown(
    val totalTokens: Long = 0L,
    val contextWindow: Long = 0L,
    val percent: Float = 0f,
    val autoCompactBuffer: Long = 0L,
    val freeTokens: Long = 0L,
    val categories: List<ContextCategory> = emptyList(),
)

/** Compaction divider card surfaced above the timeline. */
data class CompactionCard(
    val action: String = "compact",
    val tokensBefore: Long = 0L,
    val summary: String? = null,
    val error: String? = null,
    val pending: Boolean = false,
)

/** `/btw` side question and its answer. */
data class BtwAsk(
    val question: String = "",
    val answer: String? = null,
    val usage: String? = null,
    val loading: Boolean = false,
    val error: String? = null,
)

/** True when a failed tool was merely interrupted by steering/abort, not broken. */
fun ToolRun.isBenignSkip(): Boolean {
    if (!isError) return false
    val text = "$output $args".lowercase()
    val interruption = listOf("interrupt", "aborted", "cancelled", "canceled", "skipped", "steering")
        .any { it in text }
    val hardFailure = listOf("failed", "panic", "exception", "denied", "not found").any { it in text }
    return interruption && !hardFailure
}

/** The assistant message that ended the latest turn with an error or bad stop reason. */
fun ChatUiState.activeTurnError(): ChatMessage? {
    val lastAssistant = timeline.asReversed()
        .mapNotNull { (it as? ChatTimelineItem.Message)?.message }
        .firstOrNull { it.role == "assistant" }
        ?: return null
    if (lastAssistant.streaming) return null
    val stopReason = lastAssistant.stopReason?.lowercase()
    val failed = !lastAssistant.errorMessage.isNullOrBlank() ||
        stopReason == "error" ||
        stopReason == "length"
    return lastAssistant.takeIf { failed }
}

/** An image staged in the composer but not yet sent. */
data class PendingImage(
    val id: String,
    val uri: String,
    val mimeType: String = "image/jpeg",
    val fileName: String? = null,
    val dataUrl: String? = null,
)

sealed interface ChatTimelineItem {
    val key: String

    data class Message(val message: ChatMessage) : ChatTimelineItem {
        override val key: String get() = message.id
    }

    data class Tool(val tool: ToolRun) : ChatTimelineItem {
        override val key: String get() = "tool-${tool.id}"
    }

    data class BashResult(
        val id: String,
        val command: String,
        val output: String = "",
        val running: Boolean = true,
        val exitCode: Int? = null,
        val isError: Boolean = false,
        /** `!!cmd` output stays out of the model context. */
        val excludedFromContext: Boolean = false,
    ) : ChatTimelineItem {
        override val key: String get() = "bash-$id"
    }
}

data class ChatUiState(
    val timeline: List<ChatTimelineItem> = emptyList(),
    val dialog: ExtensionUiRequest? = null,
    val streaming: Boolean = false,
    val ready: Boolean = false,
    val currentModel: String? = null,
    val thinkingLevel: String? = null,
    val availableModels: List<ChatModelOption> = emptyList(),
    val error: String? = null,
    val notice: String? = null,
    val contextUsage: ContextUsageSummary? = null,
    val compacting: Boolean = false,
    val autoCompaction: Boolean = true,
    val bashRunning: Boolean = false,
    val subagents: List<SubagentItem> = emptyList(),
    val subagentSubscription: String? = null,
    val availableCommands: List<ChatSlashCommand> = emptyList(),
    val sessionStats: SessionStatsSummary? = null,
    val exportedHtmlPath: String? = null,
    val queuedCount: Int = 0,
    val pendingImages: List<PendingImage> = emptyList(),
    val fastModeEnabled: Boolean = false,
    val fastModeActive: Boolean = false,
    val tokensPerSecond: Double? = null,
    val steeringMode: String? = null,
    val followUpMode: String? = null,
    val interruptMode: String? = null,
    val autoRetry: Boolean = true,
    val retrying: Boolean = false,
    val retryAttempt: Int? = null,
    val retryMaxAttempts: Int? = null,
    val retryError: String? = null,
    val todoPhases: List<RpcTodoPhase> = emptyList(),
    val advisorConfigured: Boolean = false,
    val advisorStatus: String? = null,
    val subagentTranscript: SubagentTranscript? = null,
    val subagentTranscriptLoading: Boolean = false,
    val sessionId: String? = null,
    val branchMessages: List<BranchMessage> = emptyList(),
    val pendingOpenUrl: String? = null,
    val messagesNextCursor: String? = null,
    val totalMessagesCount: Int = 0,
    val loadingMessagesPage: Boolean = false,
    val composerDraft: String = "",
    val composerDraftSeq: Long = 0L,
    val pendingComposerAppend: String? = null,
    val branchPickerRequested: Boolean = false,
    val queuedSteering: List<String> = emptyList(),
    val queuedFollowUp: List<String> = emptyList(),
    val promptHistory: List<String> = emptyList(),
    val compactionCard: CompactionCard? = null,
    val contextBreakdown: ContextBreakdown? = null,
    val btw: BtwAsk? = null,
    val todoReminder: String? = null,
    val errorBannerDismissedFor: String? = null,
    val inspector: InspectorSnapshot = InspectorSnapshot(),
    val pendingInspectorSection: InspectorSection? = null,
    val mcpBusyServers: Set<String> = emptySet(),
    val mcpErrors: Map<String, String> = emptyMap(),
    val sessionTree: List<SessionTreeEntry> = emptyList(),
    val sessionTreeLoading: Boolean = false,
    val sessionTreeRequested: Boolean = false,
    val statsSheetRequested: Boolean = false,
) {
    val messages: List<ChatMessage>
        get() = timeline.mapNotNull { (it as? ChatTimelineItem.Message)?.message }

    val tools: List<ToolRun>
        get() = timeline.mapNotNull { (it as? ChatTimelineItem.Tool)?.tool }
}
