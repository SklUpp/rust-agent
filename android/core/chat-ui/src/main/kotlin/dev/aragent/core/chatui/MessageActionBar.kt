package dev.aragent.core.chatui

import androidx.compose.foundation.background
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
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.window.Dialog
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.LocalBlockMaxHeight

/** Maximum characters kept from one message before quoting. */
private const val MAX_QUOTE_CHARS = 2000

/** One action offered by the contextual message action bar. */
internal enum class MessageAction {
    Back,
    Copy,
    CopyMarkdown,
    Select,
    Fork,
    Rewind,
    More,
}

/** Plan action set for a user message: back, copy, select, fork, rewind. */
internal val userMessageActions: List<MessageAction> = listOf(
    MessageAction.Back,
    MessageAction.Copy,
    MessageAction.Select,
    MessageAction.Fork,
    MessageAction.Rewind,
)

/** Plan action set for an assistant message: back, copy markdown, select,
 *  overflow (copy as plain text, fork from here). */
internal val assistantMessageActions: List<MessageAction> = listOf(
    MessageAction.Back,
    MessageAction.CopyMarkdown,
    MessageAction.Select,
    MessageAction.More,
)

/** Role-based action set; every non-user message uses the assistant set. */
internal fun messageActionSet(role: String): List<MessageAction> =
    if (role == "user") userMessageActions else assistantMessageActions

/**
 * Contextual top-bar state: the message targeted by long-press and
 * whether its single-message selection sheet is open. Back/dismiss
 * clears both; closing the sheet returns to the bar.
 */
@Immutable
data class MessageActionBarState(
    val message: ChatMessage? = null,
    val selectionOpen: Boolean = false,
) {
    val barVisible: Boolean get() = message != null

    fun show(target: ChatMessage): MessageActionBarState =
        MessageActionBarState(message = target, selectionOpen = false)

    fun openSelection(): MessageActionBarState =
        if (message == null) this else copy(selectionOpen = true)

    fun closeSelection(): MessageActionBarState = copy(selectionOpen = false)

    fun dismiss(): MessageActionBarState = MessageActionBarState()
}

/** Message text as a Markdown quote block (`> ...`) capped at
 *  [MAX_QUOTE_CHARS]; null when the text has no content. */
internal fun quotedMessageText(text: String): String? {
    val trimmed = text.trim()
    if (trimmed.isEmpty()) return null
    val capped = if (trimmed.length <= MAX_QUOTE_CHARS) {
        trimmed
    } else {
        trimmed.take(MAX_QUOTE_CHARS - 1).trimEnd() + "…"
    }
    return capped.lineSequence().joinToString("\n") { line ->
        if (line.isEmpty()) ">" else "> $line"
    }
}

/** Composer input with [text] quoted above the existing draft; null
 *  when the message text is blank. */
fun quoteMessageInput(text: String, currentInput: String): String? {
    val quoted = quotedMessageText(text) ?: return null
    return if (currentInput.isBlank()) {
        "$quoted\n\n"
    } else {
        "$quoted\n\n$currentInput"
    }
}

/** Top contextual action bar shown over the chat TopBar on long-press. */
@Suppress("FunctionNaming", "LongParameterList")
@Composable
fun MessageActionBar(
    message: ChatMessage,
    menuActions: MessageMenuActions,
    onDismiss: () -> Unit,
    onSelect: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val spacing = LocalAragentSpacingTokens.current
    val rewind = menuActions.onRewind
    Row(
        modifier = modifier
            .fillMaxWidth()
            .background(MaterialTheme.colorScheme.surface)
            .padding(horizontal = spacing.xxs, vertical = spacing.xxs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
    ) {
        messageActionSet(message.role).forEach { action ->
            if (action == MessageAction.Rewind && rewind == null) return@forEach
            MessageActionBarButton(
                action = action,
                message = message,
                menuActions = menuActions,
                onDismiss = onDismiss,
                onSelect = onSelect,
            )
        }
    }
}

private fun messageActionIcon(action: MessageAction): ImageVector = when (action) {
    MessageAction.Back -> Icons.AutoMirrored.Outlined.ArrowBack
    MessageAction.Copy -> AragentIcons.Outlined.ContentCopy
    MessageAction.CopyMarkdown -> AragentIcons.Outlined.Description
    MessageAction.Select -> AragentIcons.Outlined.EditNote
    MessageAction.Fork -> AragentIcons.Outlined.CallSplit
    MessageAction.Rewind -> AragentIcons.Outlined.Undo
    MessageAction.More -> Icons.Outlined.MoreVert
}

private fun messageActionLabelRes(action: MessageAction): Int = when (action) {
    MessageAction.Back -> R.string.message_action_bar_close
    MessageAction.Copy -> R.string.message_copy_text
    MessageAction.CopyMarkdown -> R.string.message_copy_markdown
    MessageAction.Select -> R.string.message_action_select
    MessageAction.Fork -> R.string.message_branch_here
    MessageAction.Rewind -> R.string.message_rewind_here
    MessageAction.More -> R.string.message_action_more
}

/** Overflow button with its two-item menu: copy as plain text and
 *  fork from here. */
@Suppress("FunctionNaming", "LongParameterList")
@Composable
private fun MessageOverflowMenu(
    icon: ImageVector,
    description: String,
    message: ChatMessage,
    menuActions: MessageMenuActions,
    onDismiss: () -> Unit,
) {
    var menuExpanded by remember { mutableStateOf(false) }
    val clipboard = LocalClipboardManager.current
    val haptic = LocalHapticFeedback.current
    Box {
        MessageActionBarIconButton(
            icon = icon,
            description = description,
            onClick = { menuExpanded = true },
        )
        DropdownMenu(
            expanded = menuExpanded,
            onDismissRequest = { menuExpanded = false },
        ) {
            DropdownMenuItem(
                text = { Text(stringResource(R.string.message_copy_plain_text)) },
                leadingIcon = {
                    Icon(
                        imageVector = AragentIcons.Outlined.ContentCopy,
                        contentDescription = null,
                    )
                },
                onClick = {
                    menuExpanded = false
                    clipboard.setText(AnnotatedString(markdownToPlainText(message.text)))
                    haptic.performHapticFeedback(HapticFeedbackType.Confirm)
                    onDismiss()
                },
            )
            DropdownMenuItem(
                text = { Text(stringResource(R.string.message_branch_here)) },
                leadingIcon = {
                    Icon(
                        imageVector = AragentIcons.Outlined.CallSplit,
                        contentDescription = null,
                    )
                },
                onClick = {
                    menuExpanded = false
                    menuActions.onFork(message)
                    onDismiss()
                },
            )
        }
    }
}

@Suppress("FunctionNaming", "LongParameterList")
@Composable
private fun MessageActionBarButton(
    action: MessageAction,
    message: ChatMessage,
    menuActions: MessageMenuActions,
    onDismiss: () -> Unit,
    onSelect: () -> Unit,
) {
    val icon = messageActionIcon(action)
    val description = stringResource(messageActionLabelRes(action))
    if (action == MessageAction.More) {
        MessageOverflowMenu(
            icon = icon,
            description = description,
            message = message,
            menuActions = menuActions,
            onDismiss = onDismiss,
        )
        return
    }
    val onClick: () -> Unit = when (action) {
        MessageAction.Back -> onDismiss
        MessageAction.Copy, MessageAction.CopyMarkdown -> {
            {
                menuActions.onCopy(message)
                onDismiss()
            }
        }
        MessageAction.Select -> onSelect
        MessageAction.Fork -> {
            {
                menuActions.onFork(message)
                onDismiss()
            }
        }
        MessageAction.Rewind -> {
            val rewind = menuActions.onRewind
            {
                rewind?.invoke(message)
                onDismiss()
            }
        }
        MessageAction.More -> onDismiss
    }
    MessageActionBarIconButton(
        icon = icon,
        description = description,
        onClick = onClick,
    )
}

@Suppress("FunctionNaming")
@Composable
private fun MessageActionBarIconButton(
    icon: ImageVector,
    description: String,
    onClick: () -> Unit,
) {
    val dimens = LocalAragentDimensTokens.current
    IconButton(
        onClick = onClick,
        modifier = Modifier
            .minimumInteractiveComponentSize()
            .size(dimens.touchTarget),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = description,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(dimens.iconMd),
        )
    }
}

/** Modal single-message text-selection sheet: selectable body with
 *  Copy and Quote (`> ...` into the composer) icon actions. */
@Suppress("FunctionNaming", "LongMethod")
@Composable
fun MessageSelectionSheet(
    text: String,
    onDismiss: () -> Unit,
    onCopy: () -> Unit,
    onQuote: () -> Unit,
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
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    MessageActionBarIconButton(
                        icon = Icons.Outlined.Close,
                        description = stringResource(R.string.message_select_close),
                        onClick = onDismiss,
                    )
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
                HorizontalDivider(
                    modifier = Modifier.padding(vertical = spacing.xs),
                    color = MaterialTheme.colorScheme.outlineVariant,
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.End,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    MessageActionBarIconButton(
                        icon = AragentIcons.Outlined.ContentCopy,
                        description = stringResource(R.string.message_copy_text),
                        onClick = onCopy,
                    )
                    MessageActionBarIconButton(
                        icon = AragentIcons.AutoMirrored.Outlined.Chat,
                        description = stringResource(R.string.message_quote),
                        onClick = onQuote,
                    )
                }
            }
        }
    }
}
