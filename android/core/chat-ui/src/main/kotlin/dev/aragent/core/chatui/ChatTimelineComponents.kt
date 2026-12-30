package dev.aragent.core.chatui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.background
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
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.widthIn
import androidx.compose.ui.graphics.Color
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import android.widget.Toast
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.AnnotatedString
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
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.BlockRole
import dev.aragent.core.ui.BlockSlot
import dev.aragent.core.ui.MarkdownText
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone
import dev.aragent.core.ui.formatDuration
import dev.aragent.core.ui.formatRate
import dev.aragent.core.ui.formatTokens
import dev.aragent.core.ui.tnum
import dev.aragent.core.ui.LocalBlockMaxHeight
import dev.aragent.core.ui.ScrollableBlockBody
import dev.aragent.core.ui.LocalAragentStripeColors
import dev.aragent.core.ui.pulsingVerticalStripeRail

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

/** Width fraction of the widest user bubble (mockup: 88%). */
private const val USER_BUBBLE_WIDTH_FRACTION = 0.88f

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun UserMessageBubble(
    message: ChatMessage,
    onContextRequest: (ChatMessage) -> Unit = {},
    menuActions: MessageMenuActions? = null,
) {
    var textExpanded by rememberSaveable(message.id) { mutableStateOf(false) }
    var textOverflow by remember(message.id) { mutableStateOf(false) }
    val compact = menuActions != null
    val haptic = LocalHapticFeedback.current
    // Mockup user bubble (variant A): L2 surface fill, no border,
    // 12dp corners with a 3dp tail at bottom-end; width by text,
    // right-aligned, capped at 88% of the row width. The 48dp
    // min-height stays as an invisible touch zone (visualRules:
    // keep the compact look, expand the touch area invisibly).
    val userBubbleShape = RoundedCornerShape(
        topStart = 12.dp,
        topEnd = 12.dp,
        bottomEnd = 3.dp,
        bottomStart = 12.dp,
    )
    BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
        val maxBubbleWidth = maxWidth * USER_BUBBLE_WIDTH_FRACTION
        Box(
            modifier = Modifier
                .align(Alignment.CenterEnd)
                .widthIn(max = maxBubbleWidth)
                .heightIn(min = 48.dp)
                .clip(userBubbleShape)
                .background(MaterialTheme.colorScheme.surfaceContainerLow, userBubbleShape)
                .combinedClickable(
                    onClick = { if (textExpanded || textOverflow) textExpanded = !textExpanded },
                    onLongClick = {
                        haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                        onContextRequest(message)
                    },
                )
                .padding(horizontal = LocalAragentSpacingTokens.current.md, vertical = LocalAragentSpacingTokens.current.sm),
            contentAlignment = Alignment.CenterStart,
        ) {
            Column(
                verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
            ) {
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
                        Text(
                            text = message.text,
                            style = MaterialTheme.typography.bodyLarge,
                        )
                    }
                }
            }
        }
    }
}

/** Icon-only message action button: the label exists only as the
 *  contentDescription (owner directive). */
@Suppress("FunctionNaming")
@Composable
private fun MessageActionIconButton(
    icon: ImageVector,
    description: String,
    onClick: () -> Unit,
) {
    val dimens = LocalAragentDimensTokens.current
    IconButton(
        onClick = onClick,
        modifier = Modifier.size(dimens.touchTarget),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = description,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(dimens.iconMd),
        )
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

    val longPressAction: () -> Unit = {
        haptic.performHapticFeedback(HapticFeedbackType.LongPress)
        onContextRequest(message)
    }
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .combinedClickable(
                onClick = {},
                onLongClick = longPressAction,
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
                    // Thinking text is not inline-selectable in the feed:
                    // long-press opens the contextual bar and selection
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

                if (compact && !message.streaming) {
                    AssistantMessageFooter(
                        message = message,
                        modelName = if (showTurnMeta) modelName?.takeIf { it.isNotBlank() } else null,
                        onCopy = if (message.text.isNotBlank()) {
                            { menuActions?.onCopy?.invoke(message) ?: copyMessageText() }
                        } else {
                            null
                        },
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
            }
        }
    }
}

/** Minimum output tokens before the assistant footer shows duration + tok/s. */
internal const val ASSISTANT_FOOTER_MIN_OUTPUT_TOKENS = 5L

/** Minimum duration before the assistant footer shows duration + tok/s. */
internal const val ASSISTANT_FOOTER_MIN_DURATION_MS = 500L

/** Milliseconds per second for the footer tok/s conversion. */
private const val ASSISTANT_FOOTER_MS_PER_SECOND = 1_000.0

/** One token bucket rendered on the right of the assistant footer. */
internal enum class AssistantFooterTokenKind { Input, Output, CacheRead }

/** One assistant footer token bucket with its raw token count. */
internal data class AssistantFooterToken(
    val kind: AssistantFooterTokenKind,
    val count: Long,
)

/** Output rate for the assistant footer, gated on enough output tokens
 *  and duration to be meaningful; null hides both duration and tok/s. */
internal fun assistantFooterRate(tokensOut: Long?, durationMs: Long?): Double? {
    val out = tokensOut
    val duration = durationMs
    return if (out == null || duration == null) {
        null
    } else if (
        out < ASSISTANT_FOOTER_MIN_OUTPUT_TOKENS ||
        duration < ASSISTANT_FOOTER_MIN_DURATION_MS
    ) {
        null
    } else {
        out * ASSISTANT_FOOTER_MS_PER_SECOND / duration
    }
}

/** Token buckets shown on the right of the assistant footer: input
 *  (`input_tokens`, cache writes folded upstream), output, and positive
 *  cache reads. Cache reads stay a separate bucket so the invariant
 *  `total_prompt = input_tokens + cache_read_tokens` holds; no cost
 *  segment is ever emitted. */
internal fun assistantFooterTokens(message: ChatMessage): List<AssistantFooterToken> {
    val tokens = ArrayList<AssistantFooterToken>()
    messagePromptTokens(message.tokensIn)?.let {
        tokens += AssistantFooterToken(AssistantFooterTokenKind.Input, it)
    }
    message.tokensOut?.takeIf { it >= 0L }?.let {
        tokens += AssistantFooterToken(AssistantFooterTokenKind.Output, it)
    }
    message.cacheRead?.takeIf { it > 0L }?.let {
        tokens += AssistantFooterToken(AssistantFooterTokenKind.CacheRead, it)
    }
    return tokens
}

/** Assistant footer: icon-only copy at the left, historical model name
 *  when provided, gated duration + tok/s, and token buckets (↑, ↓,
 *  cache read) at the right; never cost. */
@Suppress("FunctionNaming", "LongMethod", "ComplexCondition")
@Composable
private fun AssistantMessageFooter(
    message: ChatMessage,
    modelName: String?,
    onCopy: (() -> Unit)?,
) {
    val spacing = LocalAragentSpacingTokens.current
    val tokens = remember(message) { assistantFooterTokens(message) }
    val rate = remember(message.tokensOut, message.durationMs) {
        assistantFooterRate(message.tokensOut, message.durationMs)
    }
    val rateValue = rate
    val durationValue = message.durationMs
    if (onCopy == null && modelName == null && tokens.isEmpty() && rateValue == null) return
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = spacing.sm),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        if (onCopy != null) {
            MessageActionIconButton(
                icon = AragentIcons.Outlined.ContentCopy,
                description = stringResource(R.string.message_copy_text),
                onClick = onCopy,
            )
        }
        if (rateValue != null && durationValue != null) {
            Text(
                text = stringResource(
                    R.string.chat_metrics_duration,
                    formatDuration(durationValue),
                ),
                style = MaterialTheme.typography.labelSmall.tnum,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                softWrap = false,
            )
            Text(
                text = stringResource(
                    R.string.chat_metrics_rate,
                    formatRate(rateValue),
                ),
                style = MaterialTheme.typography.labelSmall.tnum,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                softWrap = false,
            )
        }
        if (modelName != null) {
            Text(
                text = modelName,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        } else {
            Spacer(modifier = Modifier.weight(1f))
        }
        tokens.forEach { token ->
            val label = when (token.kind) {
                AssistantFooterTokenKind.Input ->
                    stringResource(R.string.chat_metrics_in_arrow, formatTokens(token.count))
                AssistantFooterTokenKind.Output ->
                    stringResource(R.string.chat_metrics_out_arrow, formatTokens(token.count))
                AssistantFooterTokenKind.CacheRead ->
                    stringResource(R.string.chat_metrics_cache_read, formatTokens(token.count))
            }
            Text(
                text = label,
                style = MaterialTheme.typography.labelSmall.tnum,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                softWrap = false,
            )
        }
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
 * label while active) with the chevron; expanded adds the duration fact
 * and renders the merged parts as a scrollable, lazily composed
 * [MarkdownText] (headings + soft inline code) bounded by
 * [LocalBlockMaxHeight]. Collapsed never invokes the markdown parser
 * and extracts its topic with plain string work.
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
            MarkdownText(
                text = bodyText,
                modifier = Modifier.fillMaxWidth(),
                selectable = selectable,
            )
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

/** Prompt segment value shared with the turn footer (OMP usage-row):
 *  cache writes are folded into `tokens_in` upstream, so the prompt
 *  segment is the reported input count clamped at zero; cache reads
 *  stay a separate segment. */
internal fun messagePromptTokens(tokensIn: Long?): Long? =
    tokensIn?.coerceAtLeast(0L)
