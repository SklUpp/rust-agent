package dev.aragent.agent

import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ToolRun

internal fun testProjector() = TimelineProjector(nowMs = { 999L })

internal fun message(id: String, role: String, text: String) =
    ChatTimelineItem.Message(
        ChatMessage(id = id, role = role, text = text),
    )

internal fun turnWithAssistantTokens() = listOf(
    ChatTimelineItem.Message(
        ChatMessage(id = "u1", role = "user", text = "hi", turnId = "turn-1"),
    ),
    ChatTimelineItem.Message(
        ChatMessage(
            id = "a1", role = "assistant", text = "done",
            tokensIn = 100L, tokensOut = 20L,
            cacheRead = 30L,
            durationMs = 40L, cost = 0.5, premiumRequests = 2L,
        ),
    ),
)

internal fun stepUser(id: String = "u1", turnId: String = "turn-1") =
    ChatTimelineItem.Message(
        ChatMessage(id = id, role = "user", text = "hi", turnId = turnId),
    )

internal fun stepAssistant(id: String, text: String, stepIndex: Int, turnId: String = "turn-1") =
    ChatTimelineItem.Message(
        ChatMessage(
            id = id, role = "assistant", text = text,
            turnId = turnId, stepIndex = stepIndex,
        ),
    )

internal fun stepTool(id: String, stepIndex: Int, name: String = "read", turnId: String = "turn-1") =
    ChatTimelineItem.Tool(
        ToolRun(
            id = id, name = name, args = "{}", running = false,
            turnId = turnId, stepIndex = stepIndex,
        ),
    )

internal fun stepThinking(id: String, thinking: String, stepIndex: Int = 0) =
    ChatTimelineItem.Message(
        ChatMessage(
            id = id, role = "assistant", text = "", thinking = thinking,
            turnId = "turn-1", stepIndex = stepIndex,
        ),
    )

internal fun feedTurn(
    turnId: String,
    userText: String,
    assistantText: String,
) = listOf(
    ChatTimelineItem.Message(
        ChatMessage(
            id = "u-$turnId", role = "user", text = userText,
            turnId = turnId, createdAt = 10L,
        ),
    ),
    ChatTimelineItem.Message(
        ChatMessage(
            id = "a-$turnId", role = "assistant", text = assistantText,
            turnId = turnId, createdAt = 20L,
        ),
    ),
)
