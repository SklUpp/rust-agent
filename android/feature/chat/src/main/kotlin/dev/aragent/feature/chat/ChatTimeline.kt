package dev.aragent.feature.chat

import android.content.Context
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.R as SharedR
import dev.aragent.core.chatui.ToolRun
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.MarkdownText
import dev.aragent.core.ui.formatTokens

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun TerminalUserLine(
    message: ChatMessage,
    onContextRequest: (ChatMessage) -> Unit = {},
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        shape = RoundedCornerShape(6.dp),
        modifier = Modifier
            .fillMaxWidth()
            .combinedClickable(
                onClick = {},
                onLongClick = { onContextRequest(message) },
            ),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(IntrinsicSize.Min),
        ) {
            Box(
                modifier = Modifier
                    .width(3.dp)
                    .fillMaxHeight()
                    .background(MaterialTheme.colorScheme.primary),
            )
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 8.dp, vertical = 6.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = ">",
                    style = AragentMono.body,
                    fontWeight = FontWeight.Bold,
                    color = MaterialTheme.colorScheme.primary,
                )
                SelectionContainer(modifier = Modifier.weight(1f)) {
                    Text(
                        text = message.text,
                        style = AragentMono.body,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun TerminalAssistantBlock(
    message: ChatMessage,
    onContextRequest: (ChatMessage) -> Unit = {},
) {
    var showThinking by rememberSaveable(message.id) { mutableStateOf(false) }
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(IntrinsicSize.Min)
            .combinedClickable(
                onClick = {},
                onLongClick = { onContextRequest(message) },
            )
            .padding(vertical = 2.dp),
    ) {
        Box(
            modifier = Modifier
                .width(2.dp)
                .fillMaxHeight()
                .background(MaterialTheme.colorScheme.outlineVariant),
        )
        Column(
            modifier = Modifier
                .weight(1f)
                .padding(start = 8.dp, end = 2.dp, top = 2.dp, bottom = 2.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = if (message.streaming) "agent …" else "agent:",
                    style = AragentMono.label,
                    color = MaterialTheme.colorScheme.primary,
                )
                if (message.thinking.isNotEmpty()) {
                    Text(
                        text = if (showThinking) "[-think ${message.thinking.length}c]" else "[+think ${message.thinking.length}c]",
                        style = AragentMono.label,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.clickable { showThinking = !showThinking },
                    )
                }
                Spacer(Modifier.weight(1f))
                if (message.text.isNotEmpty()) {
                    IconButton(
                        onClick = { clipboard.setText(AnnotatedString(message.text)) },
                        modifier = Modifier.size(AragentDimensTokens.touchTarget),
                    ) {
                        Icon(
                            imageVector = AragentIcons.Outlined.ContentCopy,
                            contentDescription = stringResource(R.string.copy_response),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(13.dp),
                        )
                    }
                }
                IconButton(
                    onClick = { onContextRequest(message) },
                    modifier = Modifier.size(AragentDimensTokens.touchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.MoreVert,
                        contentDescription = stringResource(SharedR.string.message_actions),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(14.dp),
                    )
                }
            }
            if (showThinking && message.thinking.isNotEmpty()) {
                SelectionContainer {
                    Text(
                        text = message.thinking,
                        style = AragentMono.body,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (message.text.isNotEmpty()) {
                SelectionContainer {
                    MarkdownText(
                        text = message.text,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        }
    }
}

@Composable
internal fun LoadMoreMessagesRow(
    loading: Boolean,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(enabled = enabled && !loading, onClick = onClick)
            .padding(vertical = 8.dp),
        horizontalArrangement = Arrangement.Center,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (loading) {
            CircularProgressIndicator(
                modifier = Modifier.size(14.dp),
                strokeWidth = 2.dp,
            )
            Spacer(Modifier.width(8.dp))
        }
        Text(
            text = if (loading) "Loading messages…" else "Load more messages",
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.primary,
        )
    }
}

internal sealed interface ChatRow {
    val key: String
    val contentType: String

    data class Item(val item: ChatTimelineItem) : ChatRow {
        override val key: String get() = item.key
        override val contentType: String = when (val value = item) {
            is ChatTimelineItem.Message -> when (value.message.role) {
                "user" -> "message-user"
                "assistant" -> "message-assistant"
                else -> "message-other"
            }
            is ChatTimelineItem.Tool -> "tool"
            is ChatTimelineItem.BashResult -> "bash"
        }
    }

    data class ReadGroup(val tools: List<ToolRun>) : ChatRow {
        override val key: String get() = "read-group-${tools.first().id}"
        override val contentType: String = "read-group"
    }
}

internal fun buildChatRows(timeline: List<ChatTimelineItem>, terminalMode: Boolean): List<ChatRow> {
    if (terminalMode) return timeline.map { ChatRow.Item(it) }
    val rows = mutableListOf<ChatRow>()
    val reads = mutableListOf<ToolRun>()

    fun flush() {
        if (reads.size > 1) {
            rows += ChatRow.ReadGroup(reads.toList())
        } else {
            reads.forEach { rows += ChatRow.Item(ChatTimelineItem.Tool(it)) }
        }
        reads.clear()
    }

    timeline.forEach { item ->
        val tool = (item as? ChatTimelineItem.Tool)?.tool
        if (tool != null && tool.name.equals("read", ignoreCase = true)) {
            reads += tool
        } else {
            flush()
            rows += ChatRow.Item(item)
        }
    }
    flush()
    return rows
}

@Composable
internal fun CompactionDividerCard(card: CompactionCard) {
    var expanded by rememberSaveable(card.tokensBefore, card.pending) { mutableStateOf(false) }
    Surface(
        color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.5f),
        shape = MaterialTheme.shapes.small,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clickable(enabled = card.summary != null) { expanded = !expanded }
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (card.pending) {
                    CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp)
                } else {
                    Icon(
                        imageVector = AragentIcons.Outlined.BarChart,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.secondary,
                        modifier = Modifier.size(16.dp),
                    )
                }
                Text(
                    text = if (card.pending) {
                        "Compacting context (${card.action})…"
                    } else {
                        "Context compacted (${card.action})"
                    },
                    style = MaterialTheme.typography.labelMedium,
                )
                Spacer(Modifier.weight(1f))
                if (card.tokensBefore > 0L && !card.pending) {
                    Text(
                        text = "${formatTokens(card.tokensBefore)} → …",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (card.summary != null) {
                    Icon(
                        imageVector = if (expanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
            card.error?.let { error ->
                Text(
                    text = error,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            AnimatedVisibility(visible = expanded) {
                card.summary?.let { summary ->
                    Text(
                        text = summary,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }
}

