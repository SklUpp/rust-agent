package dev.aragent.core.chatui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.ui.draw.clip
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
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.widthIn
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
import android.content.Intent
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.graphics.vector.ImageVector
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
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.MarkdownText
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone
import dev.aragent.core.ui.formatChatTime
import dev.aragent.core.ui.formatCost
import dev.aragent.core.ui.formatDuration
import dev.aragent.core.ui.formatRate
import dev.aragent.core.ui.formatTokens

// Expanded thinking caps at the `thinkingMaxHeight` dimens token; collapsed
// thinking is not rendered at all.

/** Drag distance the expanded thinking preview absorbs before the outer
 *  timeline starts scrolling (see [ThresholdScrollGate]). */
private val THINKING_SCROLL_PARENT_THRESHOLD = 120.dp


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
    Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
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
                .align(Alignment.CenterEnd)
                .widthIn(max = 360.dp)
                .clip(MaterialTheme.shapes.small)
                .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                .border(LocalAragentSpacingTokens.current.hairline, MaterialTheme.colorScheme.outlineVariant, MaterialTheme.shapes.small)
                .combinedClickable(
                    onClick = { if (textExpanded || textOverflow) textExpanded = !textExpanded },
                    onLongClick = {
                        if (menuActions != null) {
                            menuExpanded = true
                        } else {
                            onContextRequest(message)
                        }
                    },
                )
                .heightIn(min = LocalAragentDimensTokens.current.chip)
                .padding(horizontal = LocalAragentSpacingTokens.current.dense, vertical = LocalAragentSpacingTokens.current.xxs),
        ) {
            Column(
                verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
            ) {
                if (!compact) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                    ) {
                        Text(
                            text = message.role.replaceFirstChar { it.uppercase() },
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.primary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        IconButton(
                            onClick = { onContextRequest(message) },
                            modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.MoreVert,
                                contentDescription = stringResource(R.string.message_actions),
                                modifier = Modifier.size(LocalAragentSpacingTokens.current.lg),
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
                                    .padding(LocalAragentSpacingTokens.current.lg)
                                    .size(LocalAragentSpacingTokens.current.lg),
                            )
                        }
                    } else {
                        SelectionContainer {
                            Text(
                                text = message.text,
                                style = MaterialTheme.typography.bodyMedium,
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
    /** True only for the last text part of a completed turn: renders the
     *  weak model/duration/copy meta line under the text. */
    showTurnMeta: Boolean = false,
    /** Current session model name for the meta line; blank hides it. */
    modelName: String? = null,
) {
    var menuExpanded by rememberSaveable(message.id) { mutableStateOf(false) }
    // Assistant text and error bodies are always fully expanded (variant A);
    // only ThinkingBlock stays collapsible.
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
                    .padding(horizontal = LocalAragentSpacingTokens.current.xxs, vertical = LocalAragentSpacingTokens.current.xxs),
                verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
            ) {
                if (compact) {
                    if (isAdvisor || hasStatus) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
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
                        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                    ) {
                        Row(
                            modifier = Modifier.weight(1f),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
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
                                modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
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
                            modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.MoreVert,
                                contentDescription = stringResource(R.string.message_actions),
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(LocalAragentSpacingTokens.current.lg),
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
                        )
                    }
                    if (compact) {
                        markdown()
                    } else {
                        SelectionContainer { markdown() }
                    }
                }

                if (showTurnMeta && !message.streaming && message.text.isNotBlank()) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
                    ) {
                        val metaParts = ArrayList<String>(2)
                        modelName?.takeIf { it.isNotBlank() }?.let { metaParts += it }
                        message.durationMs?.takeIf { it > 0L }?.let { metaParts += formatDuration(it) }
                        if (metaParts.isNotEmpty()) {
                            Text(
                                text = metaParts.joinToString(" · "),
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false),
                            )
                        } else {
                            Spacer(modifier = Modifier.weight(1f))
                        }
                        CopyIconButton(text = message.text)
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
    val density = LocalDensity.current
    val scrollGate = remember(density) {
        ThresholdScrollGate(with(density) { THINKING_SCROLL_PARENT_THRESHOLD.toPx() })
    }
    LaunchedEffect(scrollState.maxValue, message.thinking, expanded) {
        if (expanded) {
            scrollState.scrollTo(scrollState.maxValue)
        }
    }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(MaterialTheme.shapes.small)
            .background(MaterialTheme.colorScheme.surfaceContainerLow)
            .border(LocalAragentSpacingTokens.current.hairline, MaterialTheme.colorScheme.outlineVariant, MaterialTheme.shapes.small)
            .heightIn(min = 20.dp)
            .padding(horizontal = LocalAragentSpacingTokens.current.dense, vertical = LocalAragentSpacingTokens.current.xxs),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 20.dp)
                .clickable { expanded = !expanded },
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
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
            )
        }
        if (expanded) {
            val bodyModifier = Modifier
                .fillMaxWidth()
                .heightIn(max = LocalAragentDimensTokens.current.thinkingMaxHeight)
                .nestedScroll(rememberThresholdScrollConnection(scrollGate))
                .verticalScroll(scrollState)
        .padding(start = LocalAragentSpacingTokens.current.xxs, end = LocalAragentSpacingTokens.current.xxs, bottom = LocalAragentSpacingTokens.current.xxs)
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
    val context = LocalContext.current
    DropdownMenu(
        expanded = expanded && actions != null,
        onDismissRequest = onDismiss,
    ) {
        if (actions != null) {
            MenuActionItem(
                icon = AragentIcons.Outlined.ContentCopy,
                label = stringResource(R.string.message_menu_copy),
                onClick = {
                    onDismiss()
                    actions.onCopy(message)
                },
            )
            actions.onQuote?.takeIf { message.text.isNotBlank() }?.let { onQuote ->
                MenuActionItem(
                    icon = AragentIcons.AutoMirrored.Outlined.Chat,
                    label = stringResource(R.string.message_menu_quote),
                    onClick = {
                        onDismiss()
                        onQuote(message)
                    },
                )
            }
            actions.onRewind?.takeIf { message.role == "user" }?.let { onRewind ->
                MenuActionItem(
                    icon = AragentIcons.Outlined.EditNote,
                    label = stringResource(R.string.message_menu_edit_resend),
                    onClick = {
                        onDismiss()
                        onRewind(message)
                    },
                )
            }
            MenuActionItem(
                icon = AragentIcons.Outlined.CallSplit,
                label = stringResource(R.string.message_menu_branch),
                onClick = {
                    onDismiss()
                    actions.onFork(message)
                },
            )
            if (message.text.isNotBlank()) {
                MenuActionItem(
                    icon = AragentIcons.Outlined.Share,
                    label = stringResource(R.string.message_menu_share),
                    onClick = {
                        onDismiss()
                        val sendIntent = Intent(Intent.ACTION_SEND).apply {
                            type = "text/plain"
                            putExtra(Intent.EXTRA_TEXT, message.text)
                        }
                        context.startActivity(
                            Intent.createChooser(sendIntent, null),
                        )
                    },
                )
            }
        }
    }
}

@Composable
private fun MenuActionItem(
    icon: ImageVector,
    label: String,
    onClick: () -> Unit,
) {
    DropdownMenuItem(
        text = { Text(label, style = MaterialTheme.typography.labelLarge) },
        leadingIcon = {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
            )
        },
        onClick = onClick,
        modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
    )
}

@Composable
private fun LegacyMessageFooter(message: ChatMessage) {
    val time = remember(message.createdAt) { formatChatTime(message.createdAt) }
    val metrics = legacyMessageFooterMetrics(message)
    if (time == null && metrics.isEmpty()) return
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
    ) {
        if (time != null) {
            Text(
                text = time,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (metrics.isNotEmpty()) {
            Text(
                text = metrics,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                softWrap = false,
            )
        }
    }
}


/** Prompt segment value shared with the turn footer (OMP usage-row):
 *  cache writes fold into the in segment, never a segment of their own;
 *  cache reads stay a separate segment. */
internal fun messagePromptTokens(tokensIn: Long?, cacheWrite: Long?): Long? =
    tokensIn?.let { it + (cacheWrite ?: 0L) }

@Composable
private fun legacyMessageFooterMetrics(message: ChatMessage): String {
    val placeholder = stringResource(R.string.chat_metrics_placeholder)
    val isAssistant = message.role != "user" &&
        message.role != "status" &&
        message.role != "cancel" &&
        message.role != "compaction"
    val parts = ArrayList<String>(6)
    if (isAssistant) {
        val promptTokens = messagePromptTokens(message.tokensIn, message.cacheWrite)
        parts += stringResource(
            R.string.chat_metrics_in,
            promptTokens?.let { formatTokens(it) } ?: placeholder,
        )
        parts += stringResource(
            R.string.chat_metrics_out,
            message.tokensOut?.let { formatTokens(it) } ?: placeholder,
        )
        val cacheRead = message.cacheRead
        if (cacheRead != null) {
            parts += stringResource(R.string.chat_metrics_cache_read, formatTokens(cacheRead))
        } else if (message.cacheWrite == null) {
            parts += stringResource(R.string.chat_metrics_cache, placeholder)
        }
    } else {
        messagePromptTokens(message.tokensIn, message.cacheWrite)?.let {
            parts += stringResource(R.string.chat_metrics_in, formatTokens(it))
        }
        message.tokensOut?.let { parts += stringResource(R.string.chat_metrics_out, formatTokens(it)) }
        message.cacheRead?.let { parts += stringResource(R.string.chat_metrics_cache_read, formatTokens(it)) }
    }
    if (isAssistant) {
        message.durationMs?.takeIf { it > 0L }?.let {
            parts += formatDuration(it)
        }
        message.tokensPerSecond?.takeIf { it > 0.0 }?.let { parts += "${formatRate(it)} tok/s" }
        message.ttftMs?.takeIf { it > 0L }?.let {
            parts += stringResource(
                R.string.chat_metrics_ttft,
                formatDuration(it),
            )
        }
        message.cost?.takeIf { it > 0.0 }?.let {
            parts += stringResource(
                R.string.chat_metrics_cost,
                formatCost(it, withSymbol = false),
            )
        }
        message.premiumRequests?.takeIf { it > 0L }?.let {
            parts += stringResource(R.string.chat_metrics_premium, formatTokens(it))
        }
    }
    return parts.joinToString(" | ")
}
