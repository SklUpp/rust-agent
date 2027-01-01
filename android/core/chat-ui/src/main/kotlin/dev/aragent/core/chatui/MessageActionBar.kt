package dev.aragent.core.chatui

import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.window.Dialog
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMenuItem
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.LocalBlockMaxHeight

/** Maximum characters kept from one message before quoting. */
private const val MAX_QUOTE_CHARS = 2000

/** One action offered by the long-press message popup. */
internal enum class MessageContextAction {
    CopyText,
    CopyMarkdown,
    SelectFragment,
    Quote,
    Rewind,
    Branch,
}

/** Ordered popup actions for [message]. Copy/Markdown and fragment selection
 *  need non-blank text; quote and rewind appear only when wired; branch is
 *  always available. */
internal fun messageContextActions(
    message: ChatMessage,
    hasQuote: Boolean,
    hasRewind: Boolean,
): List<MessageContextAction> {
    val actions = ArrayList<MessageContextAction>()
    if (message.text.isNotBlank()) {
        actions += MessageContextAction.CopyText
        actions += MessageContextAction.CopyMarkdown
        actions += MessageContextAction.SelectFragment
        if (hasQuote) actions += MessageContextAction.Quote
    }
    if (message.role == "user" && hasRewind) actions += MessageContextAction.Rewind
    actions += MessageContextAction.Branch
    return actions
}

private fun messageActionSpec(action: MessageContextAction): Pair<ImageVector, Int> = when (action) {
    MessageContextAction.CopyText ->
        AragentIcons.Outlined.ContentCopy to R.string.message_copy_text
    MessageContextAction.CopyMarkdown ->
        AragentIcons.Outlined.Description to R.string.message_copy_markdown
    MessageContextAction.SelectFragment ->
        AragentIcons.Outlined.EditNote to R.string.message_select_fragment
    MessageContextAction.Quote ->
        AragentIcons.AutoMirrored.Outlined.Chat to R.string.message_quote
    MessageContextAction.Rewind ->
        AragentIcons.Outlined.History to R.string.message_rewind_here
    MessageContextAction.Branch ->
        AragentIcons.Outlined.CallSplit to R.string.message_branch_here
}

private fun runMessageContextAction(
    action: MessageContextAction,
    message: ChatMessage,
    menuActions: MessageMenuActions,
    onSelectFragment: () -> Unit,
) {
    when (action) {
        MessageContextAction.CopyText,
        MessageContextAction.CopyMarkdown,
        -> menuActions.onCopy(message)
        MessageContextAction.SelectFragment -> onSelectFragment()
        MessageContextAction.Quote -> menuActions.onQuote?.invoke(message)
        MessageContextAction.Rewind -> menuActions.onRewind?.invoke(message)
        MessageContextAction.Branch -> menuActions.onFork(message)
    }
}

/** Long-press popup listing every message action directly, with no
 *  overflow submenu. "Select fragment" opens [MessageSelectionSheet]. */
@Composable
@Suppress("FunctionNaming", "LongParameterList")
internal fun MessageContextMenu(
    expanded: Boolean,
    message: ChatMessage,
    menuActions: MessageMenuActions,
    onDismiss: () -> Unit,
    onSelectFragment: () -> Unit,
) {
    val actions = messageContextActions(
        message = message,
        hasQuote = menuActions.onQuote != null,
        hasRewind = menuActions.onRewind != null,
    )
    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
    ) {
        actions.forEach { action ->
            val (icon, labelRes) = messageActionSpec(action)
            MenuActionItem(
                icon = icon,
                label = stringResource(labelRes),
                onClick = {
                    onDismiss()
                    runMessageContextAction(action, message, menuActions, onSelectFragment)
                },
            )
        }
    }
}

@Composable
@Suppress("FunctionNaming")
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

/** Popup plus its optional selection sheet for one message card. */
@Composable
@Suppress("FunctionNaming", "LongParameterList")
internal fun MessageActions(
    message: ChatMessage,
    menuActions: MessageMenuActions?,
    menuExpanded: Boolean,
    onMenuExpandedChange: (Boolean) -> Unit,
) {
    val actions = menuActions ?: return
    var selectionOpen by rememberSaveable(message.id) { mutableStateOf(false) }
    MessageContextMenu(
        expanded = menuExpanded,
        message = message,
        menuActions = actions,
        onDismiss = { onMenuExpandedChange(false) },
        onSelectFragment = {
            onMenuExpandedChange(false)
            selectionOpen = true
        },
    )
    if (selectionOpen) {
        MessageSelectionSheet(
            text = message.text,
            onDismiss = { selectionOpen = false },
            onCopy = {
                actions.onCopy(message)
                selectionOpen = false
            },
            onQuote = {
                actions.onQuote?.invoke(message)
                selectionOpen = false
            },
        )
    }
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

@Composable
@Suppress("FunctionNaming")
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
