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
    val output: String = "",
    val running: Boolean = true,
    val isError: Boolean = false,
)

data class ChatUiState(
    val messages: List<ChatMessage> = emptyList(),
    val tools: List<ToolRun> = emptyList(),
    val dialog: ExtensionUiRequest? = null,
    val streaming: Boolean = false,
    val ready: Boolean = false,
    val error: String? = null,
    val notice: String? = null,
)
