package dev.aragent.core.chatui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.MoreVert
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
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.MarkdownText
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone
import dev.aragent.core.ui.formatElapsed
import dev.aragent.core.ui.formatTokens

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun UserMessageBubble(
    message: ChatMessage,
    onContextRequest: (ChatMessage) -> Unit = {},
) {
    Box(modifier = Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
        Row(verticalAlignment = Alignment.Bottom) {
            Surface(
                color = MaterialTheme.colorScheme.primaryContainer,
                contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
                shape = RoundedCornerShape(topStart = 16.dp, topEnd = 16.dp, bottomStart = 16.dp, bottomEnd = 4.dp),
                modifier = Modifier
                    .widthIn(max = 300.dp)
                    .combinedClickable(
                        onClick = {},
                        onLongClick = { onContextRequest(message) },
                    ),
            ) {
                SelectionContainer {
                    Text(
                        text = message.text,
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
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
                    modifier = Modifier.size(15.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun AssistantMessageCard(
    message: ChatMessage,
    onCopyRequest: (ChatMessage) -> Unit = {},
    onContextRequest: (ChatMessage) -> Unit = {},
) {
    var showThinking by rememberSaveable(message.id) { mutableStateOf(false) }
    var showDetails by rememberSaveable(message.id) { mutableStateOf(false) }
    val isAdvisor = message.customType == "advisor"
    val accent = if (isAdvisor) {
        MaterialTheme.colorScheme.tertiary
    } else {
        MaterialTheme.colorScheme.primary
    }
    val metrics = remember(
        message.tokensIn,
        message.tokensOut,
        message.cacheRead,
        message.cacheWrite,
        message.durationMs,
        message.tokensPerSecond,
    ) {
        assistantMetricsText(message)
    }

    Surface(
        color = if (isAdvisor) {
            MaterialTheme.colorScheme.tertiaryContainer.copy(alpha = 0.45f)
        } else {
            MaterialTheme.colorScheme.surfaceContainerLow
        },
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier
            .fillMaxWidth()
            .combinedClickable(
                onClick = {},
                onLongClick = { onContextRequest(message) },
            ),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(2.dp),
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
                            "Advisor"
                        } else {
                            message.role.replaceFirstChar { it.uppercase() }
                        },
                        style = MaterialTheme.typography.labelLarge,
                        color = accent,
                        maxLines = 1,
                    )
                    if (message.streaming) {
                        StatusPill(label = "Streaming", tone = StatusTone.Info, loading = true)
                    } else if (message.stopReason == "length") {
                        StatusPill(label = "Truncated", tone = StatusTone.Warning)
                    } else if (message.errorMessage != null || message.stopReason == "error") {
                        StatusPill(label = "Error", tone = StatusTone.Error)
                    }
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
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
                    if (metrics.isNotEmpty()) {
                        IconButton(
                            onClick = { showDetails = !showDetails },
                            modifier = Modifier.size(AragentDimensTokens.touchTarget),
                        ) {
                            Icon(
                                imageVector = AragentIcons.Outlined.BarChart,
                                contentDescription = stringResource(R.string.message_details),
                                tint = if (showDetails) accent else MaterialTheme.colorScheme.onSurfaceVariant,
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
                            modifier = Modifier.size(15.dp),
                        )
                    }
                }
            }

            if (message.thinking.isNotEmpty()) {
                Surface(
                    color = MaterialTheme.colorScheme.surfaceContainer,
                    shape = MaterialTheme.shapes.small,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = AragentDimensTokens.touchTarget)
                        .clickable { showThinking = !showThinking },
                ) {
                    Column(modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp)) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Icon(
                                    imageVector = AragentIcons.Outlined.Psychology,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                    modifier = Modifier.size(14.dp),
                                )
                                Text(
                                    text = stringResource(R.string.thinking_chars, message.thinking.length),
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            Icon(
                                imageVector = if (showThinking) {
                                    AragentIcons.Outlined.ExpandLess
                                } else {
                                    AragentIcons.Outlined.ExpandMore
                                },
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                        AnimatedVisibility(visible = showThinking) {
                            SelectionContainer {
                                Text(
                                    text = message.thinking,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    modifier = Modifier.padding(top = 6.dp),
                                )
                            }
                        }
                    }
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

            if (metrics.isNotEmpty()) {
                AnimatedVisibility(visible = showDetails) {
                    AssistantMetricsFooter(metrics)
                }
            }
        }
    }
}

private fun assistantMetricsText(message: ChatMessage): String = buildList {
    message.tokensIn?.let { add("in ${formatTokens(it)}") }
    message.tokensOut?.let { add("out ${formatTokens(it)}") }
    message.cacheRead?.takeIf { it > 0L }?.let { add("cache ${formatTokens(it)}") }
    message.cacheWrite?.takeIf { it > 0L }?.let { add("cache miss +${formatTokens(it)}") }
    message.durationMs?.takeIf { it > 0L }?.let {
        add(if (it < 1000L) "${it}ms" else formatElapsed(it))
    }
    message.tokensPerSecond?.takeIf { it > 0.0 }?.let { add("%.1f tok/s".format(it)) }
}.joinToString(" · ")

@Composable
private fun AssistantMetricsFooter(text: String) {
    if (text.isEmpty()) return
    Text(
        text = text,
        style = MaterialTheme.typography.labelSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
    )
}
