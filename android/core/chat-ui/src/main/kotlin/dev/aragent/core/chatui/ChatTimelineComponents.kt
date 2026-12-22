package dev.aragent.core.chatui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.clickable
import androidx.compose.foundation.Image
import android.graphics.BitmapFactory
import android.util.Base64
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.font.FontStyle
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

// Expanded thinking caps at 280dp; collapsed thinking is not rendered at all.
private val THINKING_EXPANDED_MAX_HEIGHT = 280.dp

/** Local yyyy-MM-dd HH:mm:ss for turn timestamps; null when absent or unparsable. */
internal fun formatChatTime(createdAt: Long?): String? {
    if (createdAt == null || createdAt <= 0L) return null
    return runCatching {
        DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm:ss", Locale.getDefault())
            .format(Instant.ofEpochMilli(createdAt).atZone(ZoneId.systemDefault()))
    }.getOrNull()
}

/** Bounded thumbnail decode for a base64 image attachment: bounds-first
 *  sampling keeps the decoded bitmap at most [maxPx] on its long edge
 *  (tool-image precedent), so replaying a 2 MiB journal payload never
 *  allocates a full-size bitmap. Null when undecodable. */
fun decodeChatAttachmentBitmap(dataBase64: String, maxPx: Int = 512): androidx.compose.ui.graphics.ImageBitmap? {
    if (dataBase64.isBlank()) return null
    val bytes = runCatching { Base64.decode(dataBase64, Base64.NO_WRAP) }.getOrNull() ?: return null
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    var sample = 1
    while (bounds.outWidth / sample > maxPx || bounds.outHeight / sample > maxPx) {
        sample *= 2
    }
    val options = BitmapFactory.Options().apply { inSampleSize = sample }
    val bitmap = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options) ?: return null
    return bitmap.asImageBitmap()
}

@Composable
internal fun ChatAttachmentThumbnails(attachments: List<ChatAttachment>) {
    if (attachments.isEmpty()) return
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        attachments.forEachIndexed { index, attachment ->
            if (attachment.kind == "image") {
                val bitmap by produceState<androidx.compose.ui.graphics.ImageBitmap?>(null, index, attachment.dataBase64.length, attachment.dataBase64.hashCode()) {
                    value = withContext(Dispatchers.Default) {
                        decodeChatAttachmentBitmap(attachment.dataBase64)
                    }
                }
                val bmp = bitmap
                if (bmp != null) {
                    Image(
                        bitmap = bmp,
                        contentDescription = attachment.name.ifBlank { "Attached image" },
                        contentScale = ContentScale.Fit,
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(max = 180.dp)
                            .padding(0.dp),
                    )
                } else {
                    Text(
                        text = attachment.name.ifBlank { "[image]" },
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            } else {
                Text(
                    text = attachment.name.ifBlank { attachment.mime },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun UserMessageBubble(
    message: ChatMessage,
    onContextRequest: (ChatMessage) -> Unit = {},
    menuActions: MessageMenuActions? = null,
) {
    var menuExpanded by rememberSaveable(message.id) { mutableStateOf(false) }
    var textExpanded by rememberSaveable(message.id) { mutableStateOf(false) }
    var textOverflow by remember(message.id) { mutableStateOf(false) }
    val compact = menuActions != null
    Box(modifier = Modifier.fillMaxWidth()) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .combinedClickable(
                    onClick = { if (textExpanded || textOverflow) textExpanded = !textExpanded },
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
                    .padding(horizontal = 2.dp, vertical = 4.dp),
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
                ChatAttachmentThumbnails(message.attachments)
                if (message.text.isNotEmpty()) {
                    if (compact) {
                        Text(
                            text = message.text,
                            style = MaterialTheme.typography.bodyMedium,
                            modifier = Modifier.fillMaxWidth(),
                            maxLines = if (textExpanded) Int.MAX_VALUE else 4,
                            onTextLayout = { if (!textExpanded) textOverflow = it.hasVisualOverflow },
                        )
                        if (textExpanded || textOverflow) {
                            Icon(
                                imageVector = if (textExpanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                                contentDescription = stringResource(if (textExpanded) R.string.tool_show_less else R.string.chat_expand_more),
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier
                                    .clickable(role = Role.Button) { textExpanded = !textExpanded }
                                    .padding(14.dp)
                                    .size(20.dp),
                            )
                        }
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
    var errorExpanded by rememberSaveable(message.id) { mutableStateOf(false) }
    var textExpanded by rememberSaveable(message.id) { mutableStateOf(false) }
    var textTruncated by remember(message.id) { mutableStateOf(false) }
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
        Box(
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
                    .padding(horizontal = 2.dp, vertical = 2.dp),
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
                    val markdown = @Composable {
                        MarkdownText(
                            text = message.text,
                            modifier = Modifier.fillMaxWidth(),
                            blockLimit = if (textExpanded || message.streaming) Int.MAX_VALUE else 3,
                            onTruncated = { if (!textExpanded) textTruncated = it },
                        )
                    }
                    if (compact) {
                        markdown()
                    } else {
                        SelectionContainer { markdown() }
                    }
                    if ((textExpanded || textTruncated) && !message.streaming) {
                        Icon(
                            imageVector = if (textExpanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                            contentDescription = stringResource(if (textExpanded) R.string.tool_show_less else R.string.chat_expand_more),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier
                                .clickable(role = Role.Button) { textExpanded = !textExpanded }
                                .padding(14.dp)
                                .size(20.dp),
                        )
                    }
                }

                if (message.errorMessage != null && !message.streaming) {
                    // Cap provider error bodies (OMP TS
                    // MAX_TRANSCRIPT_ERROR_LINES = 8, blank lines dropped);
                    // tap expands the full text.
                    val errorText = message.errorMessage
                    val errorLines = remember(errorText) {
                        errorText.lineSequence()
                            .map { it.trim() }
                            .filter { it.isNotEmpty() }
                            .toList()
                    }
                    val visibleError = if (errorExpanded) {
                        errorText
                    } else {
                        errorLines.take(8).joinToString("\n")
                    }
                    Column(modifier = Modifier.fillMaxWidth()) {
                        Text(
                            text = visibleError,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.error,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        if (errorLines.size > 8) {
                            Icon(
                                imageVector = if (errorExpanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                                contentDescription = if (errorExpanded) {
                                    stringResource(R.string.tool_show_less)
                                } else {
                                    stringResource(R.string.tool_more_lines, errorLines.size - 8)
                                },
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier
                                    .clickable(role = Role.Button) { errorExpanded = !errorExpanded }
                                    .padding(15.dp)
                                    .size(18.dp),
                            )
                        }
                    }
                }

                if (!compact) {
                    LegacyMessageFooter(message = message)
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
    LaunchedEffect(scrollState.maxValue, message.thinking, expanded) {
        if (expanded) {
            scrollState.scrollTo(scrollState.maxValue)
        }
    }
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clickable { expanded = !expanded }
                .padding(horizontal = 2.dp, vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = stringResource(R.string.thinking_chars, message.thinking.length),
                style = MaterialTheme.typography.labelSmall.copy(fontStyle = FontStyle.Italic),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.weight(1f),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = if (expanded) "▴" else "▾",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (expanded) {
            val bodyModifier = Modifier
                .fillMaxWidth()
                .heightIn(max = THINKING_EXPANDED_MAX_HEIGHT)
                .nestedScroll(rememberBlockParentScrollConnection(scrollState))
                .verticalScroll(scrollState)
                .padding(start = 2.dp, end = 2.dp, bottom = 8.dp)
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
        style = MaterialTheme.typography.bodySmall.copy(fontStyle = FontStyle.Italic),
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
            actions.onRewind?.takeIf { message.role == "user" }?.let { onRewind ->
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.message_menu_rewind), style = MaterialTheme.typography.labelLarge) },
                    onClick = {
                        onDismiss()
                        onRewind(message)
                    },
                    modifier = Modifier.heightIn(min = AragentDimensTokens.touchTarget),
                )
            }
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
        message.ttftMs?.takeIf { it > 0L }?.let {
            parts += stringResource(
                R.string.chat_metrics_ttft,
                if (it < 1000L) "${it}ms" else formatElapsed(it),
            )
        }
        message.cost?.takeIf { it > 0.0 }?.let {
            parts += stringResource(
                R.string.chat_metrics_cost,
                String.format(Locale.US, "%.4f", it).trimEnd('0').trimEnd('.'),
            )
        }
        message.premiumRequests?.takeIf { it > 0L }?.let {
            parts += stringResource(R.string.chat_metrics_premium, formatTokens(it))
        }
    }
    return parts.joinToString(" | ")
}
