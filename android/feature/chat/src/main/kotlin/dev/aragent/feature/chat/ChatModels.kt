package dev.aragent.feature.chat

import dev.aragent.core.data.rpc.ExtensionUiRequest

data class ChatMessage(
    val id: String,
    val role: String,
    val text: String,
    val thinking: String = "",
    val streaming: Boolean = false,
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

sealed interface ChatTimelineItem {
    val key: String

    data class Message(val message: ChatMessage) : ChatTimelineItem {
        override val key: String get() = message.id
    }

    data class Tool(val tool: ToolRun) : ChatTimelineItem {
        override val key: String get() = "tool-${tool.id}"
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
) {
    val messages: List<ChatMessage>
        get() = timeline.mapNotNull { (it as? ChatTimelineItem.Message)?.message }

    val tools: List<ToolRun>
        get() = timeline.mapNotNull { (it as? ChatTimelineItem.Tool)?.tool }
}
