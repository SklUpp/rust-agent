package dev.aragent.core.chatui

import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMenuItem
import dev.aragent.core.ui.LocalAragentDimensTokens

/** Maximum characters kept from one message before quoting. */
private const val MAX_QUOTE_CHARS = 2000

/** One action offered by the long-press message popup. */
internal enum class MessageContextAction {
    Copy,
    Quote,
}

/** Ordered popup actions for [message]: Copy and optional Quote for
 *  non-blank text. The tool long-press menu mirrors the same shape
 *  with command/output copy entries. */
internal fun messageContextActions(
    message: ChatMessage,
    hasQuote: Boolean,
): List<MessageContextAction> {
    if (message.text.isBlank()) return emptyList()
    return buildList {
        add(MessageContextAction.Copy)
        if (hasQuote) add(MessageContextAction.Quote)
    }
}

private fun messageActionSpec(action: MessageContextAction): Pair<ImageVector, Int> = when (action) {
    MessageContextAction.Copy ->
        AragentIcons.Outlined.ContentCopy to R.string.message_copy_text
    MessageContextAction.Quote ->
        AragentIcons.AutoMirrored.Outlined.Chat to R.string.message_quote
}

/** Plain-text copy payload: assistant Markdown loses its syntax, user
 *  text stays verbatim. */
internal fun messagePlainText(message: ChatMessage): String =
    if (message.role == "assistant") markdownToPlainText(message.text) else message.text

/** Clipboard payload for the Copy action. */
internal fun messageCopyPayload(message: ChatMessage): String = messagePlainText(message)

private fun runMessageContextAction(
    action: MessageContextAction,
    message: ChatMessage,
    menuActions: MessageMenuActions,
) {
    when (action) {
        MessageContextAction.Copy -> menuActions.onCopy(messageCopyPayload(message))
        MessageContextAction.Quote -> menuActions.onQuote?.invoke(message)
    }
}

/** Long-press popup listing Copy and optional Quote directly. */
@Composable
@Suppress("FunctionNaming", "LongParameterList")
internal fun MessageContextMenu(
    expanded: Boolean,
    message: ChatMessage,
    menuActions: MessageMenuActions,
    onDismiss: () -> Unit,
) {
    val actions = messageContextActions(
        message = message,
        hasQuote = menuActions.onQuote != null,
    )
    DropdownMenu(
        expanded = expanded && actions.isNotEmpty(),
        onDismissRequest = onDismiss,
    ) {
        actions.forEach { action ->
            val (icon, labelRes) = messageActionSpec(action)
            MenuActionItem(
                icon = icon,
                label = stringResource(labelRes),
                onClick = {
                    onDismiss()
                    runMessageContextAction(action, message, menuActions)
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

/** Popup host for one message card. */
@Composable
@Suppress("FunctionNaming", "LongParameterList")
internal fun MessageActions(
    message: ChatMessage,
    menuActions: MessageMenuActions?,
    menuExpanded: Boolean,
    onMenuExpandedChange: (Boolean) -> Unit,
) {
    val actions = menuActions ?: return
    MessageContextMenu(
        expanded = menuExpanded,
        message = message,
        menuActions = actions,
        onDismiss = { onMenuExpandedChange(false) },
    )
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
