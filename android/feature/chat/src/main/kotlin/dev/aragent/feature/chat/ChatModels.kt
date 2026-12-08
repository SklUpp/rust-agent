package dev.aragent.feature.chat

import dev.aragent.core.data.rpc.ExtensionUiRequest
import dev.aragent.core.data.rpc.RpcTodoPhase

data class ChatMessage(
    val id: String,
    val role: String,
    val text: String,
    val thinking: String = "",
    val streaming: Boolean = false,
    val customType: String? = null,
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
)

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
    val branchMessages: List<BranchMessage> = emptyList(),
    val pendingOpenUrl: String? = null,
) {
    val messages: List<ChatMessage>
        get() = timeline.mapNotNull { (it as? ChatTimelineItem.Message)?.message }

    val tools: List<ToolRun>
        get() = timeline.mapNotNull { (it as? ChatTimelineItem.Tool)?.tool }
}
