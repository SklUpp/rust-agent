package dev.aragent.core.chatui

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.background
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.clickable
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.graphicsLayer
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
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.widthIn
import androidx.compose.ui.graphics.Color
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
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
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMotion
import dev.aragent.core.ui.BlockRole
import dev.aragent.core.ui.BlockSlot
import dev.aragent.core.ui.MarkdownText
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone
import dev.aragent.core.ui.formatDuration
import dev.aragent.core.ui.formatChatTime
import dev.aragent.core.ui.formatRate
import dev.aragent.core.ui.formatTokens
import dev.aragent.core.ui.tnum
import dev.aragent.core.ui.LocalBlockMaxHeight
import dev.aragent.core.ui.ScrollableBlockBody
import dev.aragent.core.ui.LocalAragentStripeColors
import dev.aragent.core.ui.motionTween
import dev.aragent.core.ui.pulsingVerticalStripeRail
import dev.aragent.core.ui.rememberReduceMotion

// Thinking renders on the shared block template (see ThinkingBlock):
// collapsed = one plain-text Thought line; expanded = lazily composed
// scrollable MarkdownText bounded by LocalBlockMaxHeight.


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
@Suppress("FunctionNaming")
internal fun ChatAttachmentThumbnails(
    attachments: List<ChatAttachment>,
    stagedThumbnailDecoder: ((String) -> androidx.compose.ui.graphics.ImageBitmap?)? = null,
) {
    if (attachments.isEmpty()) return
    Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
        attachments.forEachIndexed { index, attachment ->
            if (attachment.kind == "image") {
                val bitmap by produceState<androidx.compose.ui.graphics.ImageBitmap?>(
                    null,
                    index,
                    attachment.dataBase64.length,
                    attachment.dataBase64.hashCode(),
                    attachment.stagedPath,
                ) {
                    value = withContext(Dispatchers.Default) {
                        if (attachment.dataBase64.isNotBlank()) {
                            decodeChatAttachmentBitmap(attachment.dataBase64)
                        } else {
                            stagedThumbnailDecoder?.invoke(attachment.stagedPath)
                        }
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

/** Width fraction of the widest user bubble (mockup: 88%). */
private const val USER_BUBBLE_WIDTH_FRACTION = 0.88f

private val USER_BUBBLE_SHAPE = RoundedCornerShape(
    topStart = 12.dp,
    topEnd = 12.dp,
    bottomEnd = 3.dp,
    bottomStart = 12.dp,
)

/** Expand/collapse disc that straddles the bubble's bottom contour. */
private val USER_BUBBLE_EXPAND_SIZE = 36.dp
private val USER_BUBBLE_EXPAND_HALF = 18.dp

@Composable
private fun userBubbleFill(isActionTargeted: Boolean): Color = if (isActionTargeted) {
    MaterialTheme.colorScheme.primaryContainer
} else {
    MaterialTheme.colorScheme.surfaceContainerHighest
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
@Suppress("FunctionNaming")
fun UserMessageBubble(
    message: ChatMessage,
    onContextRequest: (ChatMessage) -> Unit = {},
    menuActions: MessageMenuActions? = null,
    isActionTargeted: Boolean = false,
    stagedThumbnailDecoder: ((String) -> androidx.compose.ui.graphics.ImageBitmap?)? = null,
) {
    var textExpanded by rememberSaveable(message.id) { mutableStateOf(false) }
    var textOverflow by remember(message.id) { mutableStateOf(false) }
    // Popup state is intentionally not saveable: scrolling a row away
    // must not resurrect its dropdown when the row returns.
    var menuExpanded by remember(message.id) { mutableStateOf(false) }
    val compact = menuActions != null
    val haptic = LocalHapticFeedback.current
    val reduceMotion = rememberReduceMotion()
    val showExpand = compact && (textExpanded || textOverflow)
    // Mockup user bubble (variant A): L2 surface fill, no border,
    // 12dp corners with a 3dp tail at bottom-end; width by text,
    // right-aligned, capped at 88% of the row width. The 48dp
    // min-height stays as an invisible touch zone (visualRules:
    // keep the compact look, expand the touch area invisibly).
    val userBubbleColor = userBubbleFill(isActionTargeted)
    BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
        val maxBubbleWidth = maxWidth * USER_BUBBLE_WIDTH_FRACTION
        Column(
            modifier = Modifier.fillMaxWidth(),
            horizontalAlignment = Alignment.End,
            verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
        ) {
            UserMessageCard(
                message = message,
                maxBubbleWidth = maxBubbleWidth,
                compact = compact,
                showExpand = showExpand,
                textExpanded = textExpanded,
                userBubbleColor = userBubbleColor,
                reduceMotion = reduceMotion,
                onBubbleClick = {
                    if (textExpanded || textOverflow) textExpanded = !textExpanded
                },
                onBubbleLongClick = {
                    haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                    if (menuActions != null) menuExpanded = true else onContextRequest(message)
                },
                onToggleExpand = { textExpanded = !textExpanded },
                onTextLayoutOverflow = { if (!textExpanded) textOverflow = it },
                stagedThumbnailDecoder = stagedThumbnailDecoder,
            )
            if (!showExpand) {
                UserMessageTimestamp(createdAt = message.createdAt)
            }
        }
        MessageActions(
            message = message,
            menuActions = menuActions,
            menuExpanded = menuExpanded,
            onMenuExpandedChange = { menuExpanded = it },
        )
    }
}

@Composable
@Suppress("FunctionNaming", "LongParameterList")
private fun UserMessageCard(
    message: ChatMessage,
    maxBubbleWidth: androidx.compose.ui.unit.Dp,
    compact: Boolean,
    showExpand: Boolean,
    textExpanded: Boolean,
    userBubbleColor: Color,
    reduceMotion: Boolean,
    onBubbleClick: () -> Unit,
    onBubbleLongClick: () -> Unit,
    onToggleExpand: () -> Unit,
    onTextLayoutOverflow: (Boolean) -> Unit,
    stagedThumbnailDecoder: ((String) -> androidx.compose.ui.graphics.ImageBitmap?)?,
) {
    Box(modifier = Modifier.widthIn(max = maxBubbleWidth)) {
        Box(
            modifier = Modifier
                .padding(
                    bottom = if (showExpand) USER_BUBBLE_EXPAND_HALF else 0.dp,
                )
                .heightIn(min = 48.dp)
                .clip(USER_BUBBLE_SHAPE)
                .background(userBubbleColor, USER_BUBBLE_SHAPE)
                .combinedClickable(
                    onClick = onBubbleClick,
                    onLongClick = onBubbleLongClick,
                )
                .padding(
                    horizontal = LocalAragentSpacingTokens.current.md,
                    vertical = LocalAragentSpacingTokens.current.sm,
                )
                .animateContentSize(
                    animationSpec = motionTween(
                        reduceMotion = reduceMotion,
                        durationMillis = AragentMotion.SHORT3_MS,
                        easing = AragentMotion.standard,
                    ),
                ),
            contentAlignment = Alignment.CenterStart,
        ) {
            UserMessageBody(
                message = message,
                compact = compact,
                textExpanded = textExpanded,
                reserveExpandSpace = showExpand,
                onTextLayoutOverflow = onTextLayoutOverflow,
                stagedThumbnailDecoder = stagedThumbnailDecoder,
            )
        }
        if (showExpand) {
            UserMessageExpandButton(
                expanded = textExpanded,
                onToggle = onToggleExpand,
                modifier = Modifier
                    .align(Alignment.BottomStart)
                    .padding(start = LocalAragentSpacingTokens.current.xs),
            )
            UserMessageTimestamp(
                createdAt = message.createdAt,
                modifier = Modifier.align(Alignment.BottomEnd),
            )
        }
    }
}

@Composable
@Suppress("FunctionNaming", "LongParameterList")
private fun UserMessageBody(
    message: ChatMessage,
    compact: Boolean,
    textExpanded: Boolean,
    reserveExpandSpace: Boolean,
    onTextLayoutOverflow: (Boolean) -> Unit,
    stagedThumbnailDecoder: ((String) -> androidx.compose.ui.graphics.ImageBitmap?)?,
) {
    val spacing = LocalAragentSpacingTokens.current
    Column(
        verticalArrangement = Arrangement.spacedBy(spacing.xs),
        modifier = if (reserveExpandSpace) {
            Modifier.padding(bottom = spacing.md)
        } else {
            Modifier
        },
    ) {
        ChatAttachmentThumbnails(
            attachments = message.attachments,
            stagedThumbnailDecoder = stagedThumbnailDecoder,
        )
        if (message.text.isNotEmpty()) {
            if (compact) {
                userMessageCompactText(
                    text = message.text,
                    textExpanded = textExpanded,
                    onTextLayoutOverflow = onTextLayoutOverflow,
                )
            } else {
                Text(
                    text = message.text,
                    style = MaterialTheme.typography.bodyLarge,
                )
            }
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun UserMessageTimestamp(createdAt: Long?, modifier: Modifier = Modifier) {
    val messageTime = remember(createdAt) { formatChatTime(createdAt) } ?: return
    Text(
        text = messageTime,
        style = MaterialTheme.typography.labelSmall.tnum,
        color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60),
        maxLines = 1,
        softWrap = false,
        modifier = modifier.padding(
            top = LocalAragentSpacingTokens.current.xxs,
            end = LocalAragentSpacingTokens.current.xs,
        ),
    )
}

/** Expand/collapse control embedded in the bubble's bottom-left corner. */
@Composable
@Suppress("FunctionNaming")
private fun UserMessageExpandButton(
    expanded: Boolean,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val reduceMotion = rememberReduceMotion()
    val rotation by animateFloatAsState(
        targetValue = if (expanded) 180f else 0f,
        animationSpec = motionTween(
            reduceMotion = reduceMotion,
            durationMillis = AragentMotion.SHORT2_MS,
            easing = AragentMotion.standard,
        ),
        label = "userBubbleExpandRotation",
    )
    val haptic = LocalHapticFeedback.current
    Box(
        modifier = modifier
            .size(USER_BUBBLE_EXPAND_SIZE)
            .clip(CircleShape)
            .background(MaterialTheme.colorScheme.surfaceContainerHigh, CircleShape)
            .clickable(role = Role.Button) {
                haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onToggle()
            },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = AragentIcons.Outlined.ExpandMore,
            contentDescription = stringResource(
                if (expanded) R.string.tool_show_less else R.string.chat_expand_more,
            ),
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier
                .size(LocalAragentDimensTokens.current.iconSmMd)
                .graphicsLayer { rotationZ = rotation },
        )
    }
}

/** Compact-variant body text: capped at 4 lines with an expand toggle
 *  shown while expanded or overflowing. */
@Composable
private fun userMessageCompactText(
    text: String,
    textExpanded: Boolean,
    onTextLayoutOverflow: (Boolean) -> Unit,
) {
    Text(
        text = text,
        style = MaterialTheme.typography.bodyLarge,
        maxLines = if (textExpanded) Int.MAX_VALUE else 4,
        onTextLayout = { onTextLayoutOverflow(it.hasVisualOverflow) },
    )
}

/** Whether the compact assistant status row carries anything visible:
 *  an advisor label or a status pill. Without either, the row would be
 *  an empty strip above the thinking/text body, so it is suppressed
 *  entirely. Pure so the gating stays unit-testable. */
internal fun assistantCompactHeaderVisible(isAdvisor: Boolean, hasStatus: Boolean): Boolean =
    isAdvisor || hasStatus

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun AssistantMessageCard(
    message: ChatMessage,
    onCopyRequest: (ChatMessage) -> Unit = {},
    onContextRequest: (ChatMessage) -> Unit = {},
    menuActions: MessageMenuActions? = null,
    /** Merged consecutive-thinking parts (one stripe segment each in the
     *  expanded body); null falls back to the single [ChatMessage.thinking]. */
    thinkingParts: List<String>? = null,
    /** Bright/active thinking rendering while any part streams; callers
     *  with a merged group pass `parts.any { streaming }` via the merged
     *  message's streaming flag (default derivation here). */
    thinkingActive: Boolean = message.streaming,
    isActionTargeted: Boolean = false,
) {
    val haptic = LocalHapticFeedback.current
    var menuExpanded by remember(message.id) { mutableStateOf(false) }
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

    val longPressAction: () -> Unit = {
        haptic.performHapticFeedback(HapticFeedbackType.LongPress)
        if (menuActions != null) menuExpanded = true else onContextRequest(message)
    }
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .combinedClickable(
                onClick = {},
                onLongClick = longPressAction,
            ),
    ) {
        Box(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .then(
                        if (isActionTargeted) {
                            Modifier
                                .clip(RoundedCornerShape(12.dp))
                                .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                        } else {
                            Modifier
                        },
                    )
                    .padding(vertical = LocalAragentSpacingTokens.current.sm),
                verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
            ) {
                if (compact && assistantCompactHeaderVisible(isAdvisor, hasStatus)) {
                    // Compact status row (advisor label / status pill),
                    // suppressed when it carries nothing visible (see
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
                    // Thinking text is not inline-selectable in the feed:
                    // long-press opens the message popup and selection
                    // lives in the modal sheet.
                    ThinkingBlock(
                        message = message,
                        selectable = false,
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
                        AssistantTextBlock(text = message.text)
                    }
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
            }
        }
        MessageActions(
            message = message,
            menuActions = menuActions,
            menuExpanded = menuExpanded,
            onMenuExpandedChange = { menuExpanded = it },
        )
    }
}

/** Bare §1.3 container for one assistant text segment: a single
 *  transparent [BlockRole.Meta] slot with zero inset (the card column
 *  above already supplies padding), no border/fill/collapse, wrapping
 *  by width. Code/table blocks inside [MarkdownText] stay native
 *  horizontally-scrolling containers within the flow. */
@Composable
@Suppress("FunctionNaming")
private fun AssistantTextBlock(text: String) {
    BlockSlot(
        role = BlockRole.Meta,
        contentPadding = PaddingValues(0.dp),
    ) {
        MarkdownText(
            text = text,
            modifier = Modifier.fillMaxWidth(),
            selectable = false,
        )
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
 *  `durationMs` (usage `duration_ms`) — the header shows it once expanded. */
internal fun thinkingDurationLabel(durationMs: Long?): String? =
    durationMs?.takeIf { it > 0L }?.let { formatDuration(it) }

/** Max characters kept from the reasoning text for the collapsed topic. */
internal const val THINKING_TOPIC_MAX_CHARS = 48

/** Cheap plain-text topic for the collapsed Thought line: the first
 *  logical line of the first thinking part with common markdown markers
 *  stripped and whitespace collapsed. Plain string work only — never
 *  touches the markdown parser while collapsed. */
internal fun thinkingTopic(parts: List<String>): String {
    val raw = thinkingPreviewLine(parts)
    val stripped = if (raw.isBlank()) {
        ""
    } else {
        raw
            .replace("**", "")
            .replace("__", "")
            .replace("`", "")
            .trimStart('#', '-', '>', ' ')
            .trimEnd('*', ' ', '-')
    }
    val collapsed = collapseThinkingWhitespace(stripped)
    return if (collapsed.length <= THINKING_TOPIC_MAX_CHARS) {
        collapsed
    } else {
        collapsed.take(THINKING_TOPIC_MAX_CHARS).trimEnd() + "…"
    }
}

private fun collapseThinkingWhitespace(text: String): String {
    val out = StringBuilder(text.length)
    var pendingSpace = false
    for (ch in text) {
        if (ch.isWhitespace()) {
            pendingSpace = out.isNotEmpty()
        } else {
            if (pendingSpace) {
                out.append(' ')
                pendingSpace = false
            }
            out.append(ch)
        }
    }
    return out.toString()
}

/**
 * Thought block on the shared tool-block template ([UnifiedBlockCard]),
 * padded 12dp from its 1.5dp guide so the rail never touches the label.
 * Collapsed is one muted line: "Thought <topic>" (or the streaming
 * label while active) with the chevron; expanded hides the topic from the
 * header and renders the merged parts below it as muted italic text in a
 * scrollable body bounded by [LocalBlockMaxHeight]. Collapsed never
 * invokes the markdown parser and extracts its topic with plain string work.
 */
@Composable
private fun ThinkingBlock(
    message: ChatMessage,
    selectable: Boolean = true,
    parts: List<String> = listOf(message.thinking),
    active: Boolean = message.streaming && message.text.isBlank(),
) {
    var expanded by rememberSaveable(message.id) { mutableStateOf(false) }
    val spacing = LocalAragentSpacingTokens.current
    val stripeColors = LocalAragentStripeColors.current
    val thoughtLabel = stringResource(R.string.thinking_thought_label)
    val streamingLabel = stringResource(R.string.thinking_streaming_label)
    val topic = remember(parts, active) {
        if (active) "" else thinkingTopic(parts)
    }
    val title = when {
        expanded -> thoughtLabel
        active -> streamingLabel
        topic.isBlank() -> thoughtLabel
        else -> "$thoughtLabel $topic"
    }
    val durationLabel = if (expanded) thinkingDurationLabel(message.durationMs) else null
    val expandedBody: @Composable () -> Unit = {
        val bodyText = remember(parts) {
            parts.filter { it.isNotBlank() }.joinToString("\n\n")
        }
        ScrollableBlockBody(
            modifier = Modifier.fillMaxWidth(),
            expanded = true,
            maxHeight = LocalBlockMaxHeight.current,
            fadeColor = MaterialTheme.colorScheme.background,
            softFollow = active,
            stateKey = message.id,
        ) {
            val body: @Composable () -> Unit = {
                Text(
                    text = bodyText,
                    style = MaterialTheme.typography.bodyMedium.copy(
                        fontStyle = FontStyle.Italic,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    ),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            if (selectable) SelectionContainer { body() } else body()
        }
    }
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .pulsingVerticalStripeRail(
                activeColor = stripeColors.thinkingActive,
                idleColor = stripeColors.thinkingIdle,
                active = active,
                width = CHAT_GUIDE_WIDTH,
            )
            .padding(start = spacing.md, end = spacing.sm),
    ) {
        UnifiedBlockCard(
            modifier = Modifier.fillMaxWidth(),
            borderColor = Color.Transparent,
            bordered = false,
            compactHeader = true,
            expanded = expanded,
            onToggle = { expanded = !expanded },
            title = title,
            titleItalic = true,
            titleColor = MaterialTheme.colorScheme.onSurfaceVariant,
            factsText = durationLabel,
            expandStateDescription = stringResource(
                if (expanded) R.string.chat_thinking_collapse else R.string.chat_thinking_expand,
            ),
            collapsedInput = null,
            expandedInput = expandedBody,
            expandedOutput = null,
        )
    }
}

private const val MARKDOWN_MIN_FENCE_RUN = 3
private const val MARKDOWN_TAB_STOP = 4
private const val MARKDOWN_MAX_FENCE_INDENT = 3

private data class MarkdownFenceMarker(
    val char: Char,
    val run: Int,
    val rest: String,
    val indent: Int,
) {
    fun opens(): Boolean =
        run >= MARKDOWN_MIN_FENCE_RUN && !(char == '`' && rest.contains('`'))
}

private fun markdownFenceMarker(rawLine: String): MarkdownFenceMarker? {
    var indent = 0
    var first = 0
    while (first < rawLine.length) {
        when (rawLine[first]) {
            ' ' -> indent++
            '\t' -> indent += MARKDOWN_TAB_STOP - indent % MARKDOWN_TAB_STOP
            else -> break
        }
        first++
    }
    val trimmed = rawLine.substring(first)
    val ch = trimmed.firstOrNull()?.takeIf { it == '`' || it == '~' }
    var run = 0
    if (ch != null) {
        while (run < trimmed.length && trimmed[run] == ch) run++
    }
    return if (ch != null && indent <= MARKDOWN_MAX_FENCE_INDENT) {
        MarkdownFenceMarker(ch, run, trimmed.substring(run), indent)
    } else {
        null
    }
}

private fun stripMarkdownFenceIndent(rawLine: String, maxColumns: Int): String {
    var columns = 0
    var index = 0
    while (index < rawLine.length && columns < maxColumns) {
        when (rawLine[index]) {
            ' ' -> {
                columns++
                index++
            }
            '\t' -> {
                val next = columns + (MARKDOWN_TAB_STOP - columns % MARKDOWN_TAB_STOP)
                if (next <= maxColumns) {
                    columns = next
                    index++
                } else {
                    return " ".repeat(next - maxColumns) + rawLine.substring(index + 1)
                }
            }
            else -> break
        }
    }
    return rawLine.substring(index)
}

private fun markdownPlainLine(rawLine: String): String {
    var stripped = Regex("!\\[([^]]*)]\\([^)]*\\)").replace(rawLine, "$1")
    stripped = Regex("\\[([^]]*)]\\([^)]*\\)").replace(stripped, "$1")
    stripped = stripped.replace("`", "").replace("**", "").replace("~~", "")
    // List markers before single-`*` removal (a `*` bullet would
    // otherwise lose its marker to the emphasis strip).
    stripped = stripped.replace(Regex("^(\\s*)(-|\\*|\\+)\\s+"), "$1")
    stripped = stripped.replace(Regex("^(\\s*)(\\d+)[.)]\\s+"), "$1$2. ")
    stripped = stripped.replace("*", "")
    return when {
        stripped.startsWith("#") -> stripped.trimStart('#').trimStart()
        stripped.startsWith("> ") -> stripped.drop(2)
        stripped == ">" -> ""
        else -> stripped
    }
}

/** Markdown source reduced to plain text for the overflow copy action:
 *  fence markers, heading/list/block-quote markers and inline emphasis
 *  or link syntax removed; fenced code content kept verbatim.
 *  Single underscores survive (identifiers), single asterisks do not. */
internal fun markdownToPlainText(markdown: String): String {
    val out = StringBuilder()
    var inFence = false
    var fenceChar = '`'
    var fenceLength = 0
    var fenceIndent = 0
    for (rawLine in markdown.lineSequence()) {
        val marker = markdownFenceMarker(rawLine)
        val opener = marker?.opens() == true
        val closing = inFence && opener && marker != null &&
            marker.char == fenceChar && marker.run >= fenceLength && marker.rest.isBlank()
        if (opener && !inFence && marker != null) {
            inFence = true
            fenceChar = marker.char
            fenceLength = marker.run
            fenceIndent = marker.indent
        } else if (closing) {
            inFence = false
            fenceIndent = 0
        } else {
            val text = if (inFence) {
                stripMarkdownFenceIndent(rawLine, fenceIndent)
            } else {
                markdownPlainLine(rawLine)
            }
            out.append(text).append('\n')
        }
    }
    return out.toString().trimEnd()
}

/** Prompt segment value shared with the turn footer (OMP usage-row):
 *  cache writes are folded into `tokens_in` upstream, so the prompt
 *  segment is the reported input count clamped at zero; cache reads
 *  stay a separate segment. */
internal fun messagePromptTokens(tokensIn: Long?): Long? =
    tokensIn?.coerceAtLeast(0L)
