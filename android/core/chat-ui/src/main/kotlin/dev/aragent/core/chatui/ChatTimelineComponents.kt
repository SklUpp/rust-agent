package dev.aragent.core.chatui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.clickable
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.Image
import android.graphics.BitmapFactory
import android.util.Base64
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.graphics.Color
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.AragentMenuItem
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import android.widget.Toast
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.window.Dialog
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
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentColors
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.BlockRole
import dev.aragent.core.ui.BlockSlot
import dev.aragent.core.ui.MarkdownText
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone
import dev.aragent.core.ui.formatChatTime
import dev.aragent.core.ui.formatCost
import dev.aragent.core.ui.formatDuration
import dev.aragent.core.ui.formatRate
import dev.aragent.core.ui.formatTokens
import dev.aragent.core.ui.tnum
import dev.aragent.core.ui.LocalBlockMaxHeight
import dev.aragent.core.ui.ScrollableBlockBody
import dev.aragent.core.ui.LocalAragentStripeColors
import dev.aragent.core.ui.pulsingVerticalStripeRail

// Thinking renders on the shared block template (see ThinkingBlock):
// collapsed = header row with the one-line ellipsized preview in the
// same row; expanded = body directly under the header, full-width
// scrollable bounded by LocalBlockMaxHeight.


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
    var selectionOpen by rememberSaveable(message.id) { mutableStateOf(false) }
    val compact = menuActions != null
    val haptic = LocalHapticFeedback.current
    val clipboard = LocalClipboardManager.current
    val context = LocalContext.current
    val copiedLabel = stringResource(R.string.tool_copied)
    fun copyMessageText() {
        clipboard.setText(AnnotatedString(message.text))
        haptic.performHapticFeedback(HapticFeedbackType.Confirm)
        Toast.makeText(context, copiedLabel, Toast.LENGTH_SHORT).show()
    }
    // Width by text, right-aligned, capped at 85% of the row width
    // (fillMaxWidth(0.85f) would force 85% even for one word; a
    // widthIn cap on the wrap-content bubble keeps short texts short).
    BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
        val maxBubbleWidth = maxWidth * 0.85f
        Box(
            modifier = Modifier
                .align(Alignment.CenterEnd)
                .widthIn(max = maxBubbleWidth)
                .heightIn(min = 48.dp)
                .clip(RoundedCornerShape(20.dp))
                .background(LocalAragentColors.current.userMessageBg, RoundedCornerShape(20.dp))
                .border(1.dp, LocalAragentColors.current.userMessageBorder, RoundedCornerShape(20.dp))
                .combinedClickable(
                    onClick = { if (textExpanded || textOverflow) textExpanded = !textExpanded },
                    onLongClick = {
                        haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                        if (menuActions != null) {
                            menuExpanded = true
                        } else {
                            onContextRequest(message)
                        }
                    },
                )
                .padding(horizontal = LocalAragentSpacingTokens.current.md, vertical = LocalAragentSpacingTokens.current.sm),
            contentAlignment = Alignment.CenterStart,
        ) {
            Column(
                verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
            ) {
                if (!compact) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                    ) {
                        Text(
                            text = message.role.replaceFirstChar { it.uppercase() },
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                ChatAttachmentThumbnails(message.attachments)
                if (message.text.isNotEmpty()) {
                    if (compact) {
                        Text(
                            text = message.text,
                            style = MaterialTheme.typography.bodyLarge,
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
                                    .size(LocalAragentDimensTokens.current.iconSmMd),
                            )
                        }
                    } else {
                        SelectionContainer {
                            Text(
                                text = message.text,
                                style = MaterialTheme.typography.bodyLarge,
                            )
                        }
                    }
                }
                if (!compact) {
                    LegacyMessageFooter(message = message)
                }
            }
        }
        if (menuActions != null) {
            MessageContextMenu(
                expanded = menuExpanded,
                message = message,
                menuActions = menuActions,
                onDismiss = { menuExpanded = false },
                onCopy = { copyMessageText() },
                onSelectFragment = {
                    menuExpanded = false
                    selectionOpen = true
                },
            )
        }
        if (selectionOpen) {
            MessageSelectionSheet(
                text = message.text,
                onDismiss = { selectionOpen = false },
            )
        }
    }
}

/** Whether the compact assistant status row carries anything visible:
 *  an advisor label or a status pill. Without either, the row would be
 *  an empty 48 dp overflow strip above the thinking/text body, so it is
 *  suppressed entirely (the compact dropdown menu then has no trigger
 *  for plain completed messages; non-compact cards keep their row).
 *  Pure so the gating stays unit-testable. */
internal fun assistantCompactHeaderVisible(isAdvisor: Boolean, hasStatus: Boolean): Boolean =
    isAdvisor || hasStatus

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
    /** Merged consecutive-thinking parts (one stripe segment each in the
     *  expanded body); null falls back to the single [ChatMessage.thinking]. */
    thinkingParts: List<String>? = null,
    /** Bright/active thinking rendering while any part streams; callers
     *  with a merged group pass `parts.any { streaming }` via the merged
     *  message's streaming flag (default derivation here). */
    thinkingActive: Boolean = message.streaming,
) {
    var menuExpanded by rememberSaveable(message.id) { mutableStateOf(false) }
    var selectionOpen by rememberSaveable(message.id) { mutableStateOf(false) }
    val haptic = LocalHapticFeedback.current
    val clipboard = LocalClipboardManager.current
    val context = LocalContext.current
    val copiedLabel = stringResource(R.string.tool_copied)
    fun copyMessageText() {
        clipboard.setText(AnnotatedString(message.text))
        haptic.performHapticFeedback(HapticFeedbackType.Confirm)
        Toast.makeText(context, copiedLabel, Toast.LENGTH_SHORT).show()
    }
    // Assistant text and error bodies are always fully expanded (variant A);
    // only ThinkingBlock stays collapsible.
    val compact = menuActions != null
    val isAdvisor = message.customType == "advisor"
    val accent = MaterialTheme.colorScheme.onSurfaceVariant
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

    val longPressAction: (() -> Unit)? = when {
        menuActions != null -> ({
            haptic.performHapticFeedback(HapticFeedbackType.LongPress)
            menuExpanded = true
        })
        !compact -> ({ onContextRequest(message) })
        else -> null
    }
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .then(
                if (longPressAction != null) {
                    Modifier.combinedClickable(
                        onClick = {},
                        onLongClick = longPressAction,
                    )
                } else {
                    Modifier
                },
            ),
    ) {
        Box(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(vertical = LocalAragentSpacingTokens.current.sm),
                verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
            ) {
                if (compact && assistantCompactHeaderVisible(isAdvisor, hasStatus)) {
                    // Compact overflow button on the status row: the
                    // menu target that replaces whole-card long-press
                    // (see the note above the card box). Suppressed when
                    // the row has no visible content (see
                    // assistantCompactHeaderVisible).
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = LocalAragentSpacingTokens.current.sm),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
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
                } else if (!compact) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = LocalAragentSpacingTokens.current.sm),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                    ) {
                        Row(
                            modifier = Modifier.weight(1f),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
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
                    }
                }

                if (message.thinking.isNotEmpty()) {
                    // Thinking text is not inline-selectable when a
                    // long-press owns the card gesture (menu path);
                    // the menu copies message text only, so thinking
                    // copy is not offered there (owner decision
                    // recorded in the audit pass).
                    ThinkingBlock(
                        message = message,
                        selectable = !compact && longPressAction == null,
                        parts = thinkingParts ?: listOf(message.thinking),
                        active = thinkingActive && message.text.isBlank(),
                    )
                }

                if (message.text.isNotEmpty()) {
                    // Markdown renders while streaming too: the
                    // parser treats an unterminated fence as a code
                    // block to end of text (MarkdownParser) and
                    // unclosed inline markers stay lossless, so
                    // formatting lands token by token instead of
                    // reflowing at finalization.
                    Box(modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.sm)) {
                        AssistantTextBlock(
                            text = message.text,
                            streaming = message.streaming && message.text.isNotBlank(),
                            selectable = longPressAction == null,
                        )
                    }
                }

                val turnMetaModel = modelName?.takeIf { it.isNotBlank() }
                if (showTurnMeta && !message.streaming && message.text.isNotBlank() && turnMetaModel != null) {
                    Text(
                        text = turnMetaModel,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = LocalAragentSpacingTokens.current.sm),
                    )
                }
                if (message.errorMessage != null && !message.streaming) {
                    Text(
                        text = message.errorMessage,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.error,
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = LocalAragentSpacingTokens.current.sm),
                    )
                }

                if (!compact) {
                    Box(modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.sm)) {
                        LegacyMessageFooter(message = message)
                    }
                }
            }
        if (menuActions != null) {
            MessageContextMenu(
                expanded = menuExpanded,
                message = message,
                menuActions = menuActions,
                onDismiss = { menuExpanded = false },
                onCopy = { copyMessageText() },
                onSelectFragment = {
                    menuExpanded = false
                    selectionOpen = true
                },
            )
        }
        if (selectionOpen) {
            MessageSelectionSheet(
                text = message.text,
                onDismiss = { selectionOpen = false },
            )
        }
    }
}
}

/** Bare §1.3 container for one assistant text segment: a single
 *  transparent [BlockRole.Meta] slot with zero inset (the card column
 *  above already supplies padding), no border/fill/collapse, wrapping
 *  by width. Code/table blocks inside [MarkdownText] stay native
 *  horizontally-scrolling containers within the flow. */
@Composable
private fun AssistantTextBlock(text: String, streaming: Boolean = false, selectable: Boolean = true) {
    BlockSlot(
        role = BlockRole.Meta,
        contentPadding = PaddingValues(0.dp),
    ) {
        MarkdownText(
            text = text,
            modifier = Modifier.fillMaxWidth(),
            selectable = selectable,
        )
        if (streaming) {
            androidx.compose.material3.LinearProgressIndicator(
                modifier = Modifier.fillMaxWidth().padding(top = LocalAragentSpacingTokens.current.xxs),
                strokeCap = androidx.compose.ui.graphics.StrokeCap.Round,
            )
        }
    }
}

@Composable
private fun AssistantStatusPill(message: ChatMessage) {
    when {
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

/** Formatted thinking duration, or null when no thinking-specific duration
 *  is known. [ChatMessage] carries only `createdAt` plus the whole-request
 *  `durationMs` (usage `duration_ms`) — no thinking start/finish stamps —
 *  so callers pass null today and the header drops the old char-count
 *  suffix instead of mislabeling request time as thinking time. */
internal fun thinkingDurationLabel(durationMs: Long?): String? =
    durationMs?.takeIf { it > 0L }?.let { formatDuration(it) }

/**
 * Thinking on the shared tool-block template ([UnifiedBlockCard]):
 * the header row matches tool headers exactly (same geometry and
 * typography — `Icon + Name`) with the fixed label `Thinking`; no
 * title is ever generated from the thinking text. The collapsed
 * one-line preview shares the header row (ellipsized, italic) and
 * previews the first logical line of the agent's thinking content
 * (`parts.first()`). Expanded, the body sits directly under the
 * header (no divider) at full width, wraps by width, and shows all
 * merged parts (blank line + divider between parts) in a vertical
 * scroll bounded by [LocalBlockMaxHeight] — no full-screen viewer
 * for thinking. Everything renders italic (title, preview, body).
 * Header tap and the chevron both toggle, in a compact header that
 * keeps the block's vertical footprint small. Streaming-active
 * renders bright, settled renders dim; a 4dp gray stripe (active
 * while streaming, idle once settled) runs the full height at the
 * left, with an 8dp gap after it (12dp total inset, as in the
 * prototype). The card border is transparent and its slots carry no
 * fill (§1.5).
 */
@Composable
private fun ThinkingBlock(
    message: ChatMessage,
    selectable: Boolean = true,
    parts: List<String> = listOf(message.thinking),
    active: Boolean = message.streaming && message.text.isBlank(),
) {
    var expanded by rememberSaveable(message.id) { mutableStateOf(false) }

    val preview = thinkingPreviewLine(parts)
    // Title + preview stay muted italic (§1.5); only the expanded
    // body brightens while streaming.
    val headerColor = MaterialTheme.colorScheme.onSurfaceVariant
    val previewColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha75)
    val stripeColors = LocalAragentStripeColors.current
    val partsBody: @Composable () -> Unit = {
        Column {
            parts.forEachIndexed { index, part ->
                if (index > 0) {
                    HorizontalDivider(
                        modifier = Modifier.padding(vertical = LocalAragentSpacingTokens.current.xs),
                        thickness = 1.dp,
                        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = AragentAlpha.alpha50),
                    )
                }
                ThinkingText(text = part, active = active, modifier = Modifier.fillMaxWidth())
            }
        }
    }
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .pulsingVerticalStripeRail(
                activeColor = stripeColors.thinkingActive,
                idleColor = stripeColors.thinkingIdle,
                active = active,
            ),
    ) {
        UnifiedBlockCard(
            modifier = Modifier.fillMaxWidth(),
            borderColor = Color.Transparent,
            bordered = false,
            compactHeader = true,
            expanded = expanded,
        onToggle = { expanded = !expanded },
        title = stringResource(R.string.thinking_label),
        headerIcon = AragentIcons.Outlined.Psychology,
        headerIconTint = headerColor,
        titleItalic = true,
        titleColor = headerColor,
        expandStateDescription = stringResource(
            if (expanded) R.string.chat_thinking_collapse else R.string.chat_thinking_expand,
        ),
        collapsedInput = if (preview.isNotBlank()) {
            ({
                OneLinePreviewText(
                    text = preview,
                    color = previewColor,
                    style = MaterialTheme.typography.labelMedium.copy(fontStyle = FontStyle.Italic),
                )
            })
        } else {
            null
        },
        expandedInput = ({
            val scrollBody: @Composable () -> Unit = {
                ScrollableBlockBody(
                    modifier = Modifier.fillMaxWidth(),
                    expanded = true,
                    maxHeight = LocalBlockMaxHeight.current,
                    fadeColor = MaterialTheme.colorScheme.background,
                    softFollow = active,
                    stateKey = message.id,
                ) {
                    partsBody()
                }
            }
            if (selectable) {
                SelectionContainer { scrollBody() }
            } else {
                scrollBody()
            }
        }),
        expandedOutput = null,
    )
    }

}

@Composable
private fun ThinkingText(text: String, active: Boolean, modifier: Modifier = Modifier) {
    Text(
        text = text,
        style = MaterialTheme.typography.labelMedium.copy(fontStyle = FontStyle.Italic),
        // Active (streaming) text renders bright onSurface instead.
        color = if (active) {
            MaterialTheme.colorScheme.onSurface
        } else {
            MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha75)
        },
        modifier = modifier,
    )
}

@Composable
private fun MessageContextMenu(
    expanded: Boolean,
    message: ChatMessage,
    menuActions: MessageMenuActions?,
    onDismiss: () -> Unit,
    onCopy: () -> Unit,
    onSelectFragment: () -> Unit,
) {
    // Copy routes through the wired screen action when present
    // (snackbar + VM clipboard); the local callback is the fallback.
    val copyAction: () -> Unit = menuActions?.onCopy?.let { act -> { act(message) } } ?: onCopy
    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
    ) {
        if (message.text.isNotBlank()) {
            MenuActionItem(
                icon = AragentIcons.Outlined.ContentCopy,
                label = stringResource(R.string.message_copy_text),
                onClick = {
                    onDismiss()
                    copyAction()
                },
            )
            MenuActionItem(
                icon = AragentIcons.Outlined.Description,
                label = stringResource(R.string.message_copy_markdown),
                onClick = {
                    onDismiss()
                    copyAction()
                },
            )
            MenuActionItem(
                icon = AragentIcons.Outlined.EditNote,
                label = stringResource(R.string.message_select_fragment),
                onClick = {
                    onSelectFragment()
                },
            )
            menuActions?.onQuote?.let { onQuote ->
                MenuActionItem(
                    icon = AragentIcons.AutoMirrored.Outlined.Chat,
                    label = stringResource(R.string.message_quote),
                    onClick = {
                        onDismiss()
                        onQuote(message)
                    },
                )
            }
        }
        menuActions?.onRewind?.takeIf { message.role == "user" }?.let { onRewind ->
            MenuActionItem(
                icon = AragentIcons.Outlined.History,
                label = stringResource(R.string.message_rewind_here),
                onClick = {
                    onDismiss()
                    onRewind(message)
                },
            )
        }
        menuActions?.let { actions ->
            MenuActionItem(
                icon = AragentIcons.Outlined.CallSplit,
                label = stringResource(R.string.message_branch_here),
                onClick = {
                    onDismiss()
                    actions.onFork(message)
                },
            )
        }
    }
}

@Composable
private fun MessageSelectionSheet(
    text: String,
    onDismiss: () -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    Dialog(onDismissRequest = onDismiss) {
        Surface(
            shape = MaterialTheme.shapes.large,
            color = MaterialTheme.colorScheme.surfaceContainerHigh,
        ) {
            Column(modifier = Modifier.padding(spacing.md)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = stringResource(R.string.message_select_fragment),
                        style = MaterialTheme.typography.titleMedium,
                        modifier = Modifier.weight(1f),
                    )
                    TextButton(onClick = onDismiss) {
                        Text(text = stringResource(R.string.message_select_close))
                    }
                }
                HorizontalDivider(
                    modifier = Modifier.padding(vertical = spacing.xs),
                    color = MaterialTheme.colorScheme.outlineVariant,
                )
                SelectionContainer {
                    Text(
                        text = text,
                        style = MaterialTheme.typography.bodyLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                        modifier = Modifier
                            .heightIn(max = LocalBlockMaxHeight.current)
                            .verticalScroll(rememberScrollState()),
                    )
                }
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
    AragentMenuItem(
        text = label,
        textStyle = MaterialTheme.typography.labelLarge,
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
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
    ) {
        if (time != null) {
            Text(
                text = time,
                style = MaterialTheme.typography.labelSmall.tnum,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (metrics.isNotEmpty()) {
            Text(
                text = metrics,
                style = MaterialTheme.typography.labelSmall.tnum,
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
 *  cache reads stay a separate segment. Known when either counter is
 *  reported: a lone cache write still shows as the in value. */
internal fun messagePromptTokens(tokensIn: Long?, cacheWrite: Long?): Long? =
    if (tokensIn == null && cacheWrite == null) {
        null
    } else {
        (tokensIn ?: 0L).coerceAtLeast(0L) + (cacheWrite ?: 0L).coerceAtLeast(0L)
    }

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
        message.cacheRead?.takeIf { it > 0L }?.let { cacheRead ->
            parts += stringResource(R.string.chat_metrics_cache_read, formatTokens(cacheRead))
        }
    } else {
        messagePromptTokens(message.tokensIn, message.cacheWrite)?.let {
            parts += stringResource(R.string.chat_metrics_in, formatTokens(it))
        }
        message.tokensOut?.let { parts += stringResource(R.string.chat_metrics_out, formatTokens(it)) }
        message.cacheRead?.takeIf { it > 0L }?.let { cacheRead ->
            parts += stringResource(R.string.chat_metrics_cache_read, formatTokens(cacheRead))
        }
    }
    if (isAssistant) {
        // Duration deliberately omitted: the turn footer carries
        // the single turn time (details behind its tap); per-message
        // clocks only confused the feed with three different times.
        message.tokensPerSecond?.takeIf { it > 0.0 }?.let { parts += "${formatRate(it)} tok/s" }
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
    return parts.joinToString(" ")
}
