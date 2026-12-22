package dev.aragent.core.chatui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.MarkdownText
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone
import dev.aragent.core.ui.formatElapsed
import dev.aragent.core.ui.formatTokens
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

// Collapsed thinking window shows roughly four 16sp lines; expanded caps at 280dp.
private val THINKING_COLLAPSED_MAX_HEIGHT = 64.dp
private val THINKING_EXPANDED_MAX_HEIGHT = 280.dp

/** Local HH:mm for turn timestamps; null when absent or unparsable. */
internal fun formatChatTime(createdAt: Long?): String? {
    if (createdAt == null || createdAt <= 0L) return null
    return runCatching {
        DateTimeFormatter.ofPattern("HH:mm", Locale.getDefault())
            .format(Instant.ofEpochMilli(createdAt).atZone(ZoneId.systemDefault()))
    }.getOrNull()
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun UserMessageBubble(
    message: ChatMessage,
    onContextRequest: (ChatMessage) -> Unit = {},
    menuActions: MessageMenuActions? = null,
) {
    var menuExpanded by rememberSaveable(message.id) { mutableStateOf(false) }
    val compact = menuActions != null
    Box(modifier = Modifier.fillMaxWidth()) {
        Surface(
            color = if (compact) {
                MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.55f)
            } else {
                MaterialTheme.colorScheme.surfaceContainerHigh
            },
            contentColor = MaterialTheme.colorScheme.onSurface,
            shape = RoundedCornerShape(8.dp),
            modifier = Modifier
                .fillMaxWidth()
                .combinedClickable(
                    onClick = {},
                    onLongClick = {
                        if (menuActions != null) {
                            menuExpanded = true
                        } else {
                            onContextRequest(message)
                        }
                    },
                ),
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp, vertical = 6.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (!compact) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(
                            text = message.role.replaceFirstChar { it.uppercase() },
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.weight(1f),
                            maxLines = 1,
                        )
                        IconButton(
                            onClick = { onContextRequest(message) },
                            modifier = Modifier.size(AragentDimensTokens.touchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.MoreVert,
                                contentDescription = stringResource(R.string.message_actions),
                                modifier = Modifier.size(16.dp),
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
                if (message.text.isNotEmpty()) {
                    if (compact) {
                        Text(
                            text = message.text,
                            style = MaterialTheme.typography.bodyMedium,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    } else {
                        SelectionContainer {
                            Text(
                                text = message.text,
                                style = MaterialTheme.typography.bodyMedium,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                }
                if (!compact) {
                    LegacyMessageFooter(message = message)
                }
            }
        }
        MessageDropdownMenu(
            expanded = menuExpanded,
            message = message,
            menuActions = menuActions,
            onDismiss = { menuExpanded = false },
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun AssistantMessageCard(
    message: ChatMessage,
    onCopyRequest: (ChatMessage) -> Unit = {},
    onContextRequest: (ChatMessage) -> Unit = {},
    menuActions: MessageMenuActions? = null,
) {
    var menuExpanded by rememberSaveable(message.id) { mutableStateOf(false) }
    val compact = menuActions != null
    val isAdvisor = message.customType == "advisor"
    val accent = if (isAdvisor) {
        MaterialTheme.colorScheme.tertiary
    } else {
        MaterialTheme.colorScheme.primary
    }
    val hasStatus = message.streaming ||
        message.stopReason == "length" ||
        message.errorMessage != null ||
        message.stopReason == "error"
    if (
        compact &&
        message.text.isEmpty() &&
        message.thinking.isEmpty() &&
        message.errorMessage == null &&
        !hasStatus &&
        !isAdvisor
    ) {
        return
    }

    Box(modifier = Modifier.fillMaxWidth()) {
        Surface(
            color = if (isAdvisor) {
                MaterialTheme.colorScheme.tertiaryContainer.copy(alpha = 0.45f)
            } else {
                MaterialTheme.colorScheme.surfaceContainerLow
            },
            shape = RoundedCornerShape(8.dp),
            modifier = Modifier
                .fillMaxWidth()
                .combinedClickable(
                    onClick = {},
                    onLongClick = {
                        if (menuActions != null) {
                            menuExpanded = true
                        } else {
                            onContextRequest(message)
                        }
                    },
                ),
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp, vertical = 6.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (compact) {
                    if (isAdvisor || hasStatus) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            if (isAdvisor) {
                                Icon(
                                    imageVector = AragentIcons.Outlined.AutoAwesome,
                                    contentDescription = null,
                                    tint = accent,
                                    modifier = Modifier.size(14.dp),
                                )
                                Text(
                                    text = stringResource(R.string.role_advisor),
                                    style = MaterialTheme.typography.labelSmall,
                                    color = accent,
                                    maxLines = 1,
                                )
                            }
                            AssistantStatusPill(message = message)
                        }
                    }
                } else {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Row(
                            modifier = Modifier.weight(1f),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Icon(
                                imageVector = if (isAdvisor) {
                                    AragentIcons.Outlined.AutoAwesome
                                } else {
                                    AragentIcons.Outlined.SmartToy
                                },
                                contentDescription = null,
                                tint = accent,
                                modifier = Modifier.size(15.dp),
                            )
                            Text(
                                text = if (isAdvisor) {
                                    stringResource(R.string.role_advisor)
                                } else {
                                    message.role.replaceFirstChar { it.uppercase() }
                                },
                                style = MaterialTheme.typography.labelMedium,
                                color = accent,
                                maxLines = 1,
                            )
                            AssistantStatusPill(message = message)
                        }
                        if (message.text.isNotEmpty()) {
                            IconButton(
                                onClick = { onCopyRequest(message) },
                                modifier = Modifier.size(AragentDimensTokens.touchTarget),
                            ) {
                                Icon(
                                    imageVector = AragentIcons.Outlined.ContentCopy,
                                    contentDescription = stringResource(R.string.copy_options),
                                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                    modifier = Modifier.size(15.dp),
                                )
                            }
                        }
                        IconButton(
                            onClick = { onContextRequest(message) },
                            modifier = Modifier.size(AragentDimensTokens.touchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.MoreVert,
                                contentDescription = stringResource(R.string.message_actions),
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    }
                }

                if (message.thinking.isNotEmpty()) {
                    ThinkingBlock(message = message, selectable = !compact)
                }

                if (message.text.isNotEmpty()) {
                    if (compact) {
                        MarkdownText(
                            text = message.text,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    } else {
                        SelectionContainer {
                            MarkdownText(
                                text = message.text,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                }

                if (message.errorMessage != null && !message.streaming) {
                    Text(
                        text = message.errorMessage,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.error,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }

                if (!compact) {
                    LegacyMessageFooter(message = message)
                }
            }
        }
        MessageDropdownMenu(
            expanded = menuExpanded,
            message = message,
            menuActions = menuActions,
            onDismiss = { menuExpanded = false },
        )
    }
}

@Composable
private fun AssistantStatusPill(message: ChatMessage) {
    when {
        message.streaming -> StatusPill(
            label = stringResource(R.string.message_streaming),
            tone = StatusTone.Info,
            loading = true,
        )
        message.stopReason == "length" -> StatusPill(
            label = stringResource(R.string.message_truncated),
            tone = StatusTone.Warning,
        )
        message.errorMessage != null || message.stopReason == "error" -> StatusPill(
            label = stringResource(R.string.message_error),
            tone = StatusTone.Error,
        )
        else -> Unit
    }
}

@Composable
private fun ThinkingBlock(
    message: ChatMessage,
    selectable: Boolean = true,
) {
    var expanded by rememberSaveable(message.id) { mutableStateOf(false) }
    val scrollState = rememberScrollState()
    // Keep the newest reasoning text visible while streaming or after expansion.
    LaunchedEffect(scrollState.maxValue, message.thinking, expanded) {
        scrollState.scrollTo(scrollState.maxValue)
    }
    val maxHeight = if (expanded) {
        THINKING_EXPANDED_MAX_HEIGHT
    } else {
        THINKING_COLLAPSED_MAX_HEIGHT
    }
    val bodyModifier = Modifier
        .fillMaxWidth()
        .heightIn(max = maxHeight)
        .verticalScroll(scrollState)
        .padding(horizontal = 10.dp)
        .padding(bottom = 8.dp)
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = AragentDimensTokens.touchTarget)
                    .clickable { expanded = !expanded }
                    .padding(horizontal = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = AragentIcons.Outlined.Psychology,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(14.dp),
                )
                Text(
                    text = stringResource(R.string.thinking_chars, message.thinking.length),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Icon(
                    imageVector = if (expanded) {
                        AragentIcons.Outlined.ExpandLess
                    } else {
                        AragentIcons.Outlined.ExpandMore
                    },
                    contentDescription = stringResource(
                        if (expanded) R.string.chat_thinking_collapse else R.string.chat_thinking_expand,
                    ),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(16.dp),
                )
            }
            if (selectable) {
                SelectionContainer {
                    Box(modifier = bodyModifier) {
                        ThinkingText(message = message)
                    }
                }
            } else {
                Box(modifier = bodyModifier) {
                    ThinkingText(message = message)
                }
            }
        }
    }
}

@Composable
private fun ThinkingText(message: ChatMessage) {
    Text(
        text = message.thinking,
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.fillMaxWidth(),
    )
}

@Composable
private fun MessageDropdownMenu(
    expanded: Boolean,
    message: ChatMessage,
    menuActions: MessageMenuActions?,
    onDismiss: () -> Unit,
) {
    val actions = menuActions
    DropdownMenu(
        expanded = expanded && actions != null,
        onDismissRequest = onDismiss,
    ) {
        if (actions != null) {
            DropdownMenuItem(
                text = { Text(stringResource(R.string.message_menu_copy), style = MaterialTheme.typography.labelLarge) },
                onClick = {
                    onDismiss()
                    actions.onCopy(message)
                },
                modifier = Modifier.heightIn(min = AragentDimensTokens.touchTarget),
            )
            actions.onQuote?.takeIf { message.text.isNotBlank() }?.let { onQuote ->
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.message_menu_quote), style = MaterialTheme.typography.labelLarge) },
                    onClick = {
                        onDismiss()
                        onQuote(message)
                    },
                    modifier = Modifier.heightIn(min = AragentDimensTokens.touchTarget),
                )
            }
            DropdownMenuItem(
                text = { Text(stringResource(R.string.message_menu_fork), style = MaterialTheme.typography.labelLarge) },
                onClick = {
                    onDismiss()
                    actions.onFork(message)
                },
                modifier = Modifier.heightIn(min = AragentDimensTokens.touchTarget),
            )
            DropdownMenuItem(
                text = { Text(stringResource(R.string.message_menu_rollback), style = MaterialTheme.typography.labelLarge) },
                onClick = {
                    onDismiss()
                    actions.onRollback(message)
                },
                modifier = Modifier.heightIn(min = AragentDimensTokens.touchTarget),
            )
        }
    }
}

@Composable
private fun LegacyMessageFooter(message: ChatMessage) {
    val time = remember(message.createdAt) { formatChatTime(message.createdAt) }
    val metrics = legacyMessageFooterMetrics(message)
    if (time == null && metrics.isEmpty()) return
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (time != null) {
            Text(
                text = time,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
            )
        }
        if (metrics.isNotEmpty()) {
            Text(
                text = metrics,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        }
    }
}

@Composable
private fun legacyMessageFooterMetrics(message: ChatMessage): String {
    val placeholder = stringResource(R.string.chat_metrics_placeholder)
    val isAssistant = message.role != "user"
    val parts = ArrayList<String>(6)
    if (isAssistant) {
        parts += stringResource(
            R.string.chat_metrics_in,
            message.tokensIn?.let { formatTokens(it) } ?: placeholder,
        )
        parts += stringResource(
            R.string.chat_metrics_out,
            message.tokensOut?.let { formatTokens(it) } ?: placeholder,
        )
        val cacheRead = message.cacheRead
        val cacheWrite = message.cacheWrite
        if (cacheRead == null && cacheWrite == null) {
            parts += stringResource(R.string.chat_metrics_cache, placeholder)
        } else {
            cacheRead?.let { parts += stringResource(R.string.chat_metrics_cache_read, formatTokens(it)) }
            cacheWrite?.let { parts += stringResource(R.string.chat_metrics_cache_write, formatTokens(it)) }
        }
    } else {
        message.tokensIn?.let { parts += stringResource(R.string.chat_metrics_in, formatTokens(it)) }
        message.tokensOut?.let { parts += stringResource(R.string.chat_metrics_out, formatTokens(it)) }
        message.cacheRead?.let { parts += stringResource(R.string.chat_metrics_cache_read, formatTokens(it)) }
        message.cacheWrite?.let { parts += stringResource(R.string.chat_metrics_cache_write, formatTokens(it)) }
    }
    if (isAssistant) {
        message.durationMs?.takeIf { it > 0L }?.let {
            parts += if (it < 1000L) "${it}ms" else formatElapsed(it)
        }
        message.tokensPerSecond?.takeIf { it > 0.0 }?.let { parts += "%.1f tok/s".format(it) }
    }
    return parts.joinToString(" | ")
}
