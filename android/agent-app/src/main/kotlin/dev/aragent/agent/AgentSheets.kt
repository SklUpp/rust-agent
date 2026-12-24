package dev.aragent.agent

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.clickable
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.isBenignSkip
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.LoadingRow
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.formatCompactCount
import dev.aragent.core.ui.formatCost
import kotlinx.coroutines.delay

import dev.aragent.core.chatui.ApprovalArgsPreview
import dev.aragent.core.chatui.LeftStripe

/**
 * Ticking waiting-age tag for a pending approval/ask: `waiting Ns` below a
 * minute, `waiting Nm` above. Hidden when [requestedAtMs] is 0 (unknown).
 */
@Composable
internal fun WaitingAgeTag(requestedAtMs: Long) {
    var nowMs by remember(requestedAtMs) { mutableStateOf(System.currentTimeMillis()) }
    LaunchedEffect(requestedAtMs) {
        if (requestedAtMs > 0L) {
            while (true) {
                delay(1_000)
                nowMs = System.currentTimeMillis()
            }
        }
    }
    if (requestedAtMs <= 0L) return
    val elapsedSeconds = ((nowMs - requestedAtMs).coerceAtLeast(0L) / 1_000L)
    Text(
        text = if (elapsedSeconds < 60L) {
            stringResource(R.string.approval_waiting_seconds, elapsedSeconds)
        } else {
            stringResource(R.string.approval_waiting_minutes, elapsedSeconds / 60L)
        },
        style = MaterialTheme.typography.labelSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        maxLines = 1,
    )
}

/** One-line folded approval (queued behind the head, or unfocused face). */
@Composable
internal fun FoldedApprovalRow(
    approval: UiApproval,
    queuePosition: Int = 1,
    queueTotal: Int = 1,
    onClick: (() -> Unit)? = null,
) {
    val statusColors = LocalStatusColors.current
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        contentColor = MaterialTheme.colorScheme.onSurface,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.dense)
            .then(if (onClick != null) Modifier.clickable { onClick() } else Modifier),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = LocalAragentSpacingTokens.current.md, vertical = LocalAragentSpacingTokens.current.dense),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
        ) {
            Icon(
                imageVector = AragentIcons.Outlined.Security,
                contentDescription = null,
                tint = statusColors.warning,
                modifier = Modifier.size(LocalAragentSpacingTokens.current.lg),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = approval.tool.ifBlank { stringResource(R.string.approval_required) },
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (approval.summary.isNotBlank()) {
                    Text(
                        text = approval.summary,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (queueTotal > 1) {
                Text(
                    text = stringResource(R.string.approval_queue_counter, queuePosition, queueTotal),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                )
            }
            WaitingAgeTag(approval.requestedAtMs)
            if (onClick != null) {
                Icon(
                    imageVector = AragentIcons.Outlined.ExpandMore,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                )
            }
        }
    }
}

/** One-line folded ask prompt (unfocused face); tap swaps focus to it. */
@Composable
internal fun FoldedAskRow(
    ask: UiAsk,
    onClick: () -> Unit,
) {
    val firstQuestion = ask.questions.firstOrNull()
    val subtitle = firstQuestion?.let { it.header.ifBlank { it.question } }.orEmpty()
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = MaterialTheme.colorScheme.onSurface,
        shape = MaterialTheme.shapes.medium,
        tonalElevation = 2.dp,
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.dense)
            .clickable { onClick() },
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = LocalAragentSpacingTokens.current.md, vertical = LocalAragentSpacingTokens.current.dense),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
        ) {
            Icon(
                imageVector = AragentIcons.AutoMirrored.Outlined.Chat,
                contentDescription = null,
                modifier = Modifier.size(LocalAragentSpacingTokens.current.lg),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = stringResource(R.string.ask_required),
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (subtitle.isNotBlank()) {
                    Text(
                        text = subtitle,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            WaitingAgeTag(ask.requestedAtMs)
            Icon(
                imageVector = AragentIcons.Outlined.ExpandMore,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
            )
        }
    }
}

@Composable
internal fun ApprovalCard(
    approval: UiApproval,
    error: String?,
    submitting: Boolean,
    onRespond: (Boolean) -> Unit,
    queuePosition: Int = 1,
    queueTotal: Int = 1,
    receiptMode: Boolean = false,
) {
    val statusColors = LocalStatusColors.current
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = MaterialTheme.colorScheme.onSurface,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.dense),
    ) {
        Box(modifier = Modifier.fillMaxWidth().height(IntrinsicSize.Max)) {
            LeftStripe(
                color = if (receiptMode) statusColors.success else statusColors.warning,
                modifier = Modifier.align(Alignment.CenterStart),
            )
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = LocalAragentSpacingTokens.current.md, vertical = LocalAragentSpacingTokens.current.sm),
            verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
        ) {
        // Scrollable body (capped); Deny/Allow row below stays pinned.
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = 280.dp)
                .verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
            ) {
                Icon(
                    imageVector = if (receiptMode) Icons.Outlined.Check else AragentIcons.Outlined.Security,
                    contentDescription = null,
                    tint = if (receiptMode) statusColors.success else statusColors.warning,
                    modifier = Modifier.size(LocalAragentSpacingTokens.current.lg),
                )
                Text(
                    text = approval.tool.ifBlank { stringResource(R.string.approval_required) },
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.weight(1f),
                )
                if (queueTotal > 1) {
                    Text(
                        text = stringResource(R.string.approval_queue_counter, queuePosition, queueTotal),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                    )
                }
                if (!receiptMode) WaitingAgeTag(approval.requestedAtMs)
                if (submitting) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                        strokeWidth = 2.dp,
                    )
                }
            }
            if (approval.summary.isNotBlank()) {
                Text(
                    text = approval.summary,
                    style = MaterialTheme.typography.bodySmall,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (approval.callId.isNotBlank()) {
                var detailsExpanded by rememberSaveable(approval.requestId) { mutableStateOf(false) }
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
                        .clickable { detailsExpanded = !detailsExpanded },
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = stringResource(R.string.approval_details_label),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.weight(1f),
                    )
                    Icon(
                        imageVector = if (detailsExpanded) {
                            AragentIcons.Outlined.ExpandLess
                        } else {
                            AragentIcons.Outlined.ExpandMore
                        },
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                    )
                }
                if (detailsExpanded) {
                    Text(
                        text = stringResource(R.string.approval_call_id_label) + ": " + approval.callId,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        fontFamily = FontFamily.Monospace,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (approval.args.isNotBlank()) {
                ApprovalArgsPreview(
                    toolName = approval.tool,
                    args = approval.args,
                    label = stringResource(R.string.approval_args_label),
                    copyDescription = stringResource(R.string.approval_copy_args),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }
            if (!receiptMode && error != null) {
                Text(
                    text = error,
                    color = MaterialTheme.colorScheme.error,
                    style = MaterialTheme.typography.bodySmall,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (receiptMode) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Check,
                        contentDescription = null,
                        tint = statusColors.success,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                    )
                    Text(
                        text = stringResource(R.string.approval_sent),
                        style = MaterialTheme.typography.labelMedium,
                        color = statusColors.success,
                    )
                }
            } else {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                ) {
                    OutlinedButton(
                        onClick = { onRespond(false) },
                        enabled = !submitting,
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Text(stringResource(R.string.approval_deny))
                    }
                    FilledTonalButton(
                        onClick = { onRespond(true) },
                        enabled = !submitting,
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Text(stringResource(R.string.approval_allow))
                    }
                }
            }
        }
        }
    }
}

/**
 * Interactive `ask` prompt card (engine `ask.requested`): one selectable
 * option set per question (radio, or checkbox when `multi`) plus a free-text
 * "Other" field. Answering submits via `ask.respond`; cancel dismisses.
 */
@Composable
internal fun AskCard(
    ask: UiAsk,
    error: String?,
    submitting: Boolean,
    onRespond: (List<UiAskAnswer>, Boolean) -> Unit,
) {
    var selections by remember(ask.requestId) { mutableStateOf<Map<String, List<String>>>(emptyMap()) }
    var customs by remember(ask.requestId) { mutableStateOf<Map<String, String>>(emptyMap()) }
    var expanded by rememberSaveable(ask.requestId) { mutableStateOf(true) }
    val recommendedSuffix = stringResource(R.string.ask_recommended_suffix)
    val allAnswered = ask.questions.all { question ->
        selections[question.id].orEmpty().isNotEmpty() ||
            customs[question.id].orEmpty().isNotBlank()
    }
    val focusManager = LocalFocusManager.current
    val hapticFeedback = LocalHapticFeedback.current
    LaunchedEffect(ask.requestId) {
        focusManager.clearFocus()
        hapticFeedback.performHapticFeedback(HapticFeedbackType.TextHandleMove)
    }
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = MaterialTheme.colorScheme.onSurface,
        shape = MaterialTheme.shapes.medium,
        tonalElevation = 2.dp,
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.dense),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = LocalAragentSpacingTokens.current.md, vertical = LocalAragentSpacingTokens.current.sm),
            verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
        ) {
        // Scrollable answers (capped); Cancel/Answer row below stays pinned.
        Column(
            modifier = Modifier
                .weight(1f, fill = false)
                .fillMaxWidth()
                .heightIn(max = 420.dp)
                .verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth().heightIn(min = LocalAragentDimensTokens.current.touchTarget).clickable { expanded = !expanded },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
            ) {
                Icon(
                    imageVector = AragentIcons.AutoMirrored.Outlined.Chat,
                    contentDescription = null,
                    modifier = Modifier.size(LocalAragentSpacingTokens.current.lg),
                )
                Text(
                    text = stringResource(R.string.ask_required),
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.weight(1f),
                )
                WaitingAgeTag(ask.requestedAtMs)
                Icon(
                    imageVector = if (expanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                    contentDescription = null,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                )
                if (submitting) {
                    CircularProgressIndicator(modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm), strokeWidth = 2.dp)
                }
            }
            if (expanded) {
            ask.questions.forEach { question ->
                if (question.header.isNotBlank()) {
                    Text(
                        text = question.header,
                        style = MaterialTheme.typography.labelMedium,
                        color = LocalStatusColors.current.warning,
                    )
                }
                Text(
                    text = question.question,
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                question.options.forEachIndexed { index, option ->
                    val selected = option.label in selections[question.id].orEmpty()
                    // Display only: submitted/stored value stays the raw option.label.
                    val displayLabel = stripMarkdownLite(option.label)
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .combinedClickable(
                                onClick = {
                                    val current = selections[question.id].orEmpty()
                                    selections = selections + (
                                        question.id to if (question.multi) {
                                            if (selected) current - option.label else current + option.label
                                        } else {
                                            listOf(option.label)
                                        }
                                        )
                                },
                            ),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        if (question.multi) {
                            Checkbox(checked = selected, onCheckedChange = null)
                        } else {
                            RadioButton(selected = selected, onClick = null)
                        }
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = displayLabel +
                                    if (question.recommended == index) recommendedSuffix else "",
                                style = MaterialTheme.typography.bodyMedium,
                            )
                            if (option.description.isNotBlank()) {
                                Text(
                                    text = option.description,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            if (option.preview.isNotBlank()) {
                                Text(
                                    text = option.preview,
                                    style = MaterialTheme.typography.bodySmall,
                                    fontFamily = FontFamily.Monospace,
                                )
                            }
                        }
                    }
                }
                OutlinedTextField(
                    value = customs[question.id].orEmpty(),
                    onValueChange = { text -> customs = customs + (question.id to text) },
                    label = { Text(stringResource(R.string.ask_other)) },
                    modifier = Modifier.fillMaxWidth(),
                    enabled = !submitting,
                )
            }
            }
        }
            if (error != null) {
                Text(
                    text = error,
                    color = MaterialTheme.colorScheme.error,
                    style = MaterialTheme.typography.bodySmall,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
            ) {
                OutlinedButton(
                    onClick = { onRespond(emptyList(), true) },
                    enabled = !submitting,
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                ) {
                    Text(stringResource(R.string.ask_cancel))
                }
                Button(
                    onClick = {
                        onRespond(
                            ask.questions.map { question ->
                                UiAskAnswer(
                                    id = question.id,
                                    selectedOptions = selections[question.id].orEmpty(),
                                    customInput = customs[question.id].orEmpty().trim(),
                                )
                            },
                            false,
                        )
                    },
                    enabled = allAnswered && !submitting,
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                ) {
                    Text(stringResource(R.string.ask_answer))
                }
            }
        }
    }
}

private val markdownLinkRegex = Regex("""\[([^\]]+)\]\([^)]*\)""")
private val markdownBoldStarRegex = Regex("""\*\*([^*]+)\*\*""")
private val markdownBoldUnderscoreRegex = Regex("""(?<![A-Za-z0-9])__([^_]+)__(?![A-Za-z0-9])""")
private val markdownItalicStarRegex = Regex("""\*([^*]+)\*""")
private val markdownItalicUnderscoreRegex = Regex("""(?<![A-Za-z0-9])_([^_]+)_(?![A-Za-z0-9])""")

/** Lite markdown strip for option labels (display only): `[text](url)` -> `text`,
 * backtick markers removed, `**`/`__`/`*`/`_` emphasis markers removed keeping
 * the inner text. Underscore emphasis requires a non-alphanumeric boundary so
 * identifiers like `snake_case` stay untouched, as does any marker-free text. */
internal fun stripMarkdownLite(input: String): String {
    if (input.none { it == '`' || it == '*' || it == '_' || it == '[' }) return input
    var result = markdownLinkRegex.replace(input) { it.groupValues[1] }
    result = result.replace("`", "")
    var previous = ""
    do {
        previous = result
        result = markdownBoldStarRegex.replace(result) { it.groupValues[1] }
        result = markdownBoldUnderscoreRegex.replace(result) { it.groupValues[1] }
        result = markdownItalicStarRegex.replace(result) { it.groupValues[1] }
        result = markdownItalicUnderscoreRegex.replace(result) { it.groupValues[1] }
    } while (result != previous)
    return result
}

internal data class SessionGroups(
    val rightNow: List<UiSession>,
    val recent: List<UiSession>,
    val earlier: List<UiSession>,
)

internal const val RECENT_SESSIONS_CAP = 20

/**
 * Partitions sessions for the sheet: the current session alone in
 * Right-now when [showCurrentInRightNow] (running / pending approval /
 * pending ask), otherwise every session newest-first with the first
 * [RECENT_SESSIONS_CAP] in Recent and the rest in Earlier.
 */
internal fun groupSessionsForSheet(
    sessions: List<UiSession>,
    currentSessionId: String?,
    showCurrentInRightNow: Boolean,
): SessionGroups {
    val current = sessions.firstOrNull { it.id == currentSessionId }
    val rightNow = if (showCurrentInRightNow && current != null) listOf(current) else emptyList()
    val rest = sessions
        .filter { session -> rightNow.none { it.id == session.id } }
        .sortedByDescending { it.lastActivityAt ?: it.createdAt }
    return SessionGroups(
        rightNow = rightNow,
        recent = rest.take(RECENT_SESSIONS_CAP),
        earlier = rest.drop(RECENT_SESSIONS_CAP),
    )
}

@Composable
private fun InlineApprovalRow(
    approval: UiApproval,
    submitting: Boolean,
    onRespond: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = LocalAragentSpacingTokens.current.md, top = LocalAragentSpacingTokens.current.xxs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
    ) {
        Text(
            text = listOf(
                approval.tool.ifBlank { stringResource(R.string.approval_required) },
                approval.summary,
            ).filter { it.isNotBlank() }.joinToString(" | "),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        TextButton(
            onClick = { onRespond(false) },
            enabled = !submitting,
            modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
        ) {
            Text(stringResource(R.string.approval_deny))
        }
        Button(
            onClick = { onRespond(true) },
            enabled = !submitting,
            modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
        ) {
            Text(stringResource(R.string.approval_allow))
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SessionsSheet(
    state: AgentChatUiState,
    viewModel: AgentChatViewModel,
    onOpenSessionInfo: () -> Unit,
) {
    var query by rememberSaveable { mutableStateOf("") }
    var currentFolderOnly by rememberSaveable { mutableStateOf(false) }
    var deleteTarget by remember { mutableStateOf<UiSession?>(null) }
    var renameTarget by remember { mutableStateOf<UiSession?>(null) }
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val canMutate = state.connected &&
        !state.connecting &&
        !state.running &&
        !state.sessionBusy &&
        !state.sessionsLoading
    val canRefresh = canMutate
    val currentWorkspace = state.sessionInfo.workspace.trim()
    val canFilterCurrentFolder = currentWorkspace.isNotEmpty()
    val useCurrentFolder = currentFolderOnly && canFilterCurrentFolder
    val filteredSessions = remember(state.sessions, query, useCurrentFolder, currentWorkspace) {
        val scoped = if (useCurrentFolder) {
            state.sessions.filter { sameWorkspacePath(it.workspace, currentWorkspace) }
        } else {
            state.sessions
        }
        val needle = query.trim()
        if (needle.isEmpty()) {
            scoped
        } else {
            scoped.filter { session ->
                session.id.contains(needle, ignoreCase = true) ||
                    session.workspace.contains(needle, ignoreCase = true) ||
                    session.title.contains(needle, ignoreCase = true)
            }
        }
    }
    val pendingApprovalHead = state.pendingApprovals.firstOrNull() ?: state.approval
    val showCurrentInRightNow = state.running ||
        state.pendingApprovals.isNotEmpty() ||
        state.approval != null ||
        state.ask != null
    val sessionGroups = remember(filteredSessions, state.sessionId, showCurrentInRightNow) {
        groupSessionsForSheet(filteredSessions, state.sessionId, showCurrentInRightNow)
    }
    ModalBottomSheet(
        onDismissRequest = viewModel::closeSessions,
        sheetState = sheetState,
    ) {
        val error = state.error
        LazyColumn(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding(),
            contentPadding = PaddingValues(
                start = LocalAragentSpacingTokens.current.md,
                top = LocalAragentSpacingTokens.current.sm,
                end = LocalAragentSpacingTokens.current.md,
                bottom = LocalAragentSpacingTokens.current.xl,
            ),
            verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
        ) {
            item(key = "sessions-header") {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                ) {
                    Text(
                        text = stringResource(R.string.sessions_title),
                        style = MaterialTheme.typography.titleMedium,
                        modifier = Modifier.weight(1f),
                    )
                    IconButton(
                        onClick = viewModel::refreshSessions,
                        enabled = canRefresh,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        if (state.sessionsLoading) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                                strokeWidth = 2.dp,
                            )
                        } else {
                            Icon(
                                imageVector = Icons.Outlined.Refresh,
                                contentDescription = stringResource(R.string.sessions_refresh_description),
                            )
                        }
                    }
                    IconButton(
                        onClick = onOpenSessionInfo,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Info,
                            contentDescription = stringResource(R.string.session_info_title),
                        )
                    }
                    TextButton(
                        onClick = viewModel::newSession,
                        enabled = canMutate,
                        modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Add,
                            contentDescription = null,
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                        )
                        Text(
                            text = stringResource(R.string.sessions_new),
                            modifier = Modifier.padding(start = LocalAragentSpacingTokens.current.xs),
                        )
                    }
                }
            }
            item(key = "sessions-search") {
                OutlinedTextField(
                    value = query,
                    onValueChange = { query = it },
                    singleLine = true,
                    placeholder = { Text(stringResource(R.string.sessions_search_hint)) },
                    leadingIcon = {
                        Icon(
                            imageVector = Icons.Outlined.Search,
                            contentDescription = null,
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                        )
                    },
                    trailingIcon = if (query.isNotEmpty()) {
                        {
                            IconButton(
                                onClick = { query = "" },
                                modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                            ) {
                                Icon(
                                    imageVector = Icons.Outlined.Close,
                                    contentDescription = stringResource(R.string.sessions_clear_search),
                                )
                            }
                        }
                    } else {
                        null
                    },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            item(key = "sessions-filter") {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                ) {
                    FilterChip(
                        selected = !useCurrentFolder,
                        onClick = { currentFolderOnly = false },
                        label = { Text(stringResource(R.string.sessions_filter_all)) },
                        modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                    )
                    FilterChip(
                        selected = useCurrentFolder,
                        onClick = { currentFolderOnly = true },
                        enabled = canFilterCurrentFolder,
                        label = { Text(stringResource(R.string.sessions_filter_current)) },
                        modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                    )
                }
            }
            if (error != null) {
                item(key = "sessions-error") {
                    ErrorBannerCard(
                        errorText = error,
                        onDismiss = viewModel::dismissError,
                    )
                }
            }
            when {
                state.sessionsLoading && state.sessions.isEmpty() -> {
                    item(key = "sessions-loading") {
                        LoadingRow(label = stringResource(R.string.sessions_loading))
                    }
                }
                state.sessions.isEmpty() -> {
                    item(key = "sessions-empty") {
                        EmptySheetMessage(
                            title = stringResource(R.string.sessions_empty_title),
                            body = stringResource(R.string.sessions_empty_body),
                        )
                    }
                }
                filteredSessions.isEmpty() -> {
                    item(key = "sessions-no-match") {
                        Column(verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs)) {
                            EmptySheetMessage(
                                title = stringResource(R.string.sessions_no_match_title),
                                body = stringResource(R.string.sessions_no_match_body),
                            )
                            TextButton(
                                onClick = {
                                    query = ""
                                    currentFolderOnly = false
                                },
                                modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                            ) {
                                Text(stringResource(R.string.sessions_clear_search))
                            }
                        }
                    }
                }
                else -> {
                    val groupSections = listOfNotNull(
                        sessionGroups.rightNow.takeIf { it.isNotEmpty() }?.let {
                            R.string.sessions_group_right_now to it
                        },
                        sessionGroups.recent.takeIf { it.isNotEmpty() }?.let {
                            R.string.recent_sessions_title to it
                        },
                        sessionGroups.earlier.takeIf { it.isNotEmpty() }?.let {
                            R.string.sessions_group_earlier to it
                        },
                    )
                    groupSections.forEach { (headerRes, groupSessions) ->
                        item(key = "session-group-header-$headerRes") {
                            Text(
                                text = stringResource(headerRes),
                                style = MaterialTheme.typography.titleSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        items(groupSessions, key = { "session-${it.id}" }) { session ->
                            val isCurrent = session.id == state.sessionId
                            Column {
                                SessionRow(
                                    session = session,
                                    isCurrent = isCurrent,
                                    needsYou = isCurrent && pendingApprovalHead != null,
                                    currentModel = state.model,
                                    canOpen = isCurrent || canMutate,
                                    canRename = canMutate && !session.corrupt,
                                    canDelete = canMutate,
                                    onOpen = {
                                        if (isCurrent) {
                                            viewModel.closeSessions()
                                        } else {
                                            viewModel.openSession(session.id)
                                        }
                                    },
                                    onRename = { renameTarget = session },
                                    onDelete = { deleteTarget = session },
                                )
                                if (isCurrent && pendingApprovalHead != null) {
                                    InlineApprovalRow(
                                        approval = pendingApprovalHead,
                                        submitting = state.approvalSubmitting,
                                        onRespond = viewModel::respondApproval,
                                    )
                                }
                            }
                        }
                    }
                    if (state.sessionsLoading) {
                        item(key = "sessions-refreshing") {
                            LoadingRow(label = stringResource(R.string.sessions_refreshing))
                        }
                    }
                }
            }
        }
    }
    val target = deleteTarget
    if (target != null) {
        DeleteSessionDialog(
            session = target,
            canDelete = canMutate,
            onConfirm = {
                deleteTarget = null
                viewModel.deleteSession(target.id)
            },
            onDismiss = { deleteTarget = null },
        )
    }
    val rename = renameTarget
    if (rename != null) {
        val initialTitle = rename.title.trim().ifBlank {
            workspaceDisplayName(rename.workspace).ifBlank { shortSessionId(rename.id) }
        }
        RenameSessionDialog(
            session = rename,
            initialTitle = initialTitle,
            onConfirm = { newTitle ->
                renameTarget = null
                viewModel.renameSession(rename.id, newTitle)
            },
            onDismiss = { renameTarget = null },
        )
    }
}

@Composable
private fun SessionRow(
    session: UiSession,
    isCurrent: Boolean,
    needsYou: Boolean = false,
    currentModel: String,
    canOpen: Boolean,
    canRename: Boolean,
    canDelete: Boolean,
    onOpen: () -> Unit,
    onRename: () -> Unit,
    onDelete: () -> Unit,
) {
    val workspace = session.workspace.trim()
    val title = session.title.trim().ifBlank {
        workspaceDisplayName(workspace).ifBlank { shortSessionId(session.id) }
    }
    val path = workspace.ifBlank { stringResource(R.string.sessions_workspace_unknown) }
    val age = formatRelativeAge(session.lastActivityAt ?: session.createdAt)
        ?: stringResource(R.string.sessions_unknown_time)
    val size = session.fileSizeBytes?.let { formatSessionSize(it) }
    val rawModel = session.model.trim().ifBlank {
        if (isCurrent) currentModel.trim() else ""
    }
    val meta = listOfNotNull(age, size, rawModel.takeIf { it.isNotBlank() })
        .joinToString(" | ")
    var menuOpen by remember(session.id) { mutableStateOf(false) }
    val statusColors = LocalStatusColors.current
    val openDescription = stringResource(R.string.sessions_open_description, title)
    Surface(
        color = if (isCurrent) {
            MaterialTheme.colorScheme.surfaceContainerHigh
        } else {
            MaterialTheme.colorScheme.surfaceContainer
        },
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .combinedClickable(
                enabled = canOpen,
                onClickLabel = openDescription,
                onLongClickLabel = stringResource(R.string.sessions_actions_label),
                onClick = onOpen,
                onLongClick = { menuOpen = true },
            ),
    ) {
        Box(modifier = Modifier.fillMaxWidth().height(IntrinsicSize.Max)) {
            if (isCurrent) {
                LeftStripe(
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.align(Alignment.CenterStart),
                )
            }
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = LocalAragentSpacingTokens.current.md, vertical = LocalAragentSpacingTokens.current.sm),
                verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                ) {
                    Box(
                        modifier = Modifier.width(LocalAragentSpacingTokens.current.md),
                        contentAlignment = Alignment.Center,
                    ) {
                        if (isCurrent) {
                            Text(
                                text = "›",
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = FontWeight.SemiBold,
                                color = LocalStatusColors.current.warning,
                            )
                        }
                    }
                    Text(
                        text = title,
                        style = MaterialTheme.typography.bodyMedium,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    if (session.corrupt) {
                        Text(
                            text = stringResource(R.string.sessions_corrupt),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.error,
                            maxLines = 1,
                        )
                    }
                    if (needsYou) {
                        Text(
                            text = stringResource(R.string.sessions_needs_you),
                            style = MaterialTheme.typography.labelSmall,
                            color = statusColors.warning,
                            maxLines = 1,
                        )
                    }
                    if (isCurrent) {
                        Text(
                            text = stringResource(R.string.sessions_current),
                            style = MaterialTheme.typography.labelSmall,
                            color = LocalStatusColors.current.warning,
                            maxLines = 1,
                        )
                    }
                    Text(
                        text = meta,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.widthIn(max = 150.dp),
                    )
                }
                Text(
                    text = path,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            DropdownMenu(
                expanded = menuOpen,
                onDismissRequest = { menuOpen = false },
            ) {
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.sessions_action_open), maxLines = 1) },
                    enabled = canOpen,
                    onClick = {
                        menuOpen = false
                        onOpen()
                    },
                )
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.sessions_rename_title), maxLines = 1) },
                    enabled = canRename,
                    onClick = {
                        menuOpen = false
                        onRename()
                    },
                )
                DropdownMenuItem(
                    text = {
                        Text(
                            text = stringResource(R.string.sessions_delete_confirm),
                            color = MaterialTheme.colorScheme.error,
                            maxLines = 1,
                        )
                    },
                    enabled = canDelete,
                    onClick = {
                        menuOpen = false
                        onDelete()
                    },
                )
            }
        }
    }
}

@Composable
private fun RenameSessionDialog(
    session: UiSession,
    initialTitle: String,
    onConfirm: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    var title by rememberSaveable(session.id) { mutableStateOf(initialTitle) }
    val trimmed = title.trim()
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.sessions_rename_title)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm)) {
                OutlinedTextField(
                    value = title,
                    onValueChange = { title = it },
                    singleLine = true,
                    placeholder = { Text(stringResource(R.string.sessions_rename_hint)) },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = {
            TextButton(
                onClick = { onConfirm(trimmed) },
                enabled = trimmed.isNotEmpty(),
                modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
            ) {
                Text(stringResource(R.string.sessions_rename_save))
            }
        },
        dismissButton = {
            TextButton(
                onClick = onDismiss,
                modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
            ) {
                Text(stringResource(R.string.cancel))
            }
        },
    )
}

private fun sameWorkspacePath(left: String, right: String): Boolean {
    val normalizedLeft = left.trim().trimEnd('/', '\\')
    val normalizedRight = right.trim().trimEnd('/', '\\')
    return normalizedLeft.isNotEmpty() && normalizedLeft == normalizedRight
}

@Composable
private fun DeleteSessionDialog(
    session: UiSession,
    canDelete: Boolean,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    val workspace = session.workspace.trim()
    val message = if (workspace.isNotEmpty()) {
        stringResource(
            R.string.sessions_delete_message,
            session.id,
            workspaceDisplayName(workspace),
        )
    } else {
        stringResource(R.string.sessions_delete_message_no_workspace, session.id)
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.sessions_delete_title)) },
        text = {
            Text(
                text = message,
                style = MaterialTheme.typography.bodyMedium,
            )
        },
        confirmButton = {
            TextButton(
                onClick = onConfirm,
                enabled = canDelete,
                modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
            ) {
                Text(
                    text = stringResource(R.string.sessions_delete_confirm),
                    color = if (canDelete) {
                        MaterialTheme.colorScheme.error
                    } else {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    },
                )
            }
        },
        dismissButton = {
            TextButton(
                onClick = onDismiss,
                modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
            ) {
                Text(stringResource(R.string.cancel))
            }
        },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SessionInfoSheet(
    state: AgentChatUiState,
    onDismiss: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = LocalAragentSpacingTokens.current.lg)
                .padding(bottom = LocalAragentSpacingTokens.current.xl),
            verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.md),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.session_info_title),
                    style = MaterialTheme.typography.titleMedium,
                    modifier = Modifier.weight(1f),
                )
                IconButton(
                    onClick = onDismiss,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = stringResource(R.string.close),
                    )
                }
            }
            SheetSection(title = stringResource(R.string.session_info_status_section)) {
                InfoRow(
                    label = stringResource(R.string.session_info_connection),
                    value = connectionLabel(state),
                )
                InfoRow(
                    label = stringResource(R.string.session_info_status),
                    value = agentStatusLabel(state),
                )
            }
            val sessionId = state.sessionId?.takeIf { it.isNotBlank() }
            if (sessionId == null) {
                EmptySheetMessage(
                    title = stringResource(R.string.session_info_empty_title),
                    body = stringResource(R.string.session_info_empty_body),
                )
            } else {
                SheetSection(title = stringResource(R.string.session_info_session_section)) {
                    CopyableInfoRow(
                        label = stringResource(R.string.session_info_session_id),
                        value = sessionId,
                        copyValue = sessionId,
                        copyDescription = stringResource(R.string.session_info_copy_id),
                        stateKey = "session-info-id",
                        monospace = true,
                    )
                    val workspace = state.sessionInfo.workspace
                    CopyableInfoRow(
                        label = stringResource(R.string.session_info_workspace),
                        value = if (workspace.isNotBlank()) {
                            workspaceDisplayName(workspace)
                        } else {
                            stringResource(R.string.session_info_not_recorded)
                        },
                        copyValue = workspace.takeIf { it.isNotBlank() },
                        copyDescription = stringResource(R.string.session_info_copy_workspace),
                        stateKey = "session-info-workspace",
                        monospace = true,
                    )
                    InfoRow(
                        label = stringResource(R.string.session_info_created),
                        value = formatSessionTime(state.sessionInfo.createdAt)
                            ?: stringResource(R.string.session_info_not_recorded),
                    )
                    InfoRow(
                        label = stringResource(R.string.session_info_last_seq),
                        value = if (state.sessionInfo.lastSeq >= 0L) {
                            state.sessionInfo.lastSeq.toString()
                        } else {
                            stringResource(R.string.session_info_no_events)
                        },
                    )
                    val currentMessageCount = state.sessions
                        .firstOrNull { it.id == sessionId }?.messageCount
                    InfoRow(
                        label = stringResource(R.string.session_info_message_count),
                        value = currentMessageCount?.let { formatCompactCount(it) }
                            ?: stringResource(R.string.session_info_not_recorded),
                    )
                    InfoRow(
                        label = stringResource(R.string.session_info_interrupted_calls),
                        value = formatCompactCount(state.sessionInfo.interruptedCalls.toLong()),
                    )
                    InfoRow(
                        label = stringResource(R.string.session_info_interrupted_turns),
                        value = formatCompactCount(state.sessionInfo.interruptedTurns.toLong()),
                    )
                }
                val counts = remember(state.timeline) {
                    TimelineCounts.from(state.timeline)
                }
                SheetSection(title = stringResource(R.string.session_info_transcript_section)) {
                    InfoRow(
                        label = stringResource(R.string.session_info_user_messages),
                        value = formatCompactCount(counts.userMessages.toLong()),
                    )
                    InfoRow(
                        label = stringResource(R.string.session_info_assistant_messages),
                        value = formatCompactCount(counts.assistantMessages.toLong()),
                    )
                    InfoRow(
                        label = stringResource(R.string.session_info_tools),
                        value = formatCompactCount(counts.tools.toLong()),
                    )
                    InfoRow(
                        label = stringResource(R.string.session_info_failed_tools),
                        value = formatCompactCount(counts.failedTools.toLong()),
                    )
                    InfoRow(
                        label = stringResource(R.string.session_info_truncated_tools),
                        value = formatCompactCount(counts.truncatedTools.toLong()),
                    )
                }
                val usageStats = state.sessionStats
                val currentSessionStats = state.sessions.firstOrNull { it.id == sessionId }
                if (usageStats != null || currentSessionStats != null) {
                    SheetSection(title = stringResource(R.string.session_info_usage_section)) {
                        (currentSessionStats?.model?.takeIf { it.isNotBlank() }
                            ?: state.model.takeIf { it.isNotBlank() })?.let { model ->
                            InfoRow(label = stringResource(R.string.chat_stats_model), value = model)
                        }
                        usageStats?.let { stats ->
                            InfoRow(
                                label = stringResource(R.string.chat_stats_turns),
                                value = formatCompactCount(stats.turns),
                            )
                            stats.tokensIn?.let {
                                InfoRow(label = stringResource(R.string.chat_stats_tokens_in), value = formatCompactCount(it))
                            }
                            stats.tokensOut?.let {
                                InfoRow(label = stringResource(R.string.chat_stats_tokens_out), value = formatCompactCount(it))
                            }
                            stats.totalTokens?.let {
                                InfoRow(label = stringResource(R.string.chat_stats_total_tokens), value = formatCompactCount(it))
                            }
                            stats.reasoningTokens?.let {
                                InfoRow(label = stringResource(R.string.chat_stats_reasoning), value = formatCompactCount(it))
                            }
                            stats.cacheReadTokens?.let {
                                InfoRow(label = stringResource(R.string.chat_stats_cache_read), value = formatCompactCount(it))
                            }
                            stats.cacheWriteTokens?.let {
                                InfoRow(label = stringResource(R.string.chat_stats_cache_write), value = formatCompactCount(it))
                            }
                            InfoRow(
                                label = stringResource(R.string.chat_stats_tool_calls),
                                value = formatCompactCount(stats.toolCalls),
                            )
                            stats.cost?.takeIf { it > 0.0 }?.let {
                                InfoRow(label = stringResource(R.string.chat_stats_cost), value = formatCost(it))
                            }
                            stats.premiumRequests?.takeIf { it > 0L }?.let {
                                InfoRow(label = stringResource(R.string.chat_stats_premium), value = formatCompactCount(it))
                            }
                        }
                        if (usageStats == null) {
                            InfoRow(
                                label = stringResource(R.string.chat_stats_turns),
                                value = formatCompactCount(counts.userMessages.toLong()),
                            )
                            InfoRow(
                                label = stringResource(R.string.chat_stats_tool_calls),
                                value = formatCompactCount(counts.tools.toLong()),
                            )
                        }
                        currentSessionStats?.fileSizeBytes?.let { bytes ->
                            InfoRow(
                                label = stringResource(R.string.chat_stats_size),
                                value = formatSessionBytes(bytes),
                            )
                        }
                        currentSessionStats?.lastActivityAt?.let { updatedAt ->
                            formatSessionTime(updatedAt)?.let { value ->
                                InfoRow(label = stringResource(R.string.chat_stats_updated), value = value)
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SheetSection(
    title: String,
    content: @Composable () -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs)) {
        Text(
            text = title,
            style = MaterialTheme.typography.titleSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Surface(
            color = MaterialTheme.colorScheme.surfaceContainer,
            shape = MaterialTheme.shapes.small,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(
                    horizontal = LocalAragentSpacingTokens.current.md,
                    vertical = LocalAragentSpacingTokens.current.sm,
                ),
                verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
            ) {
                content()
            }
        }
    }
}

@Composable
private fun InfoRow(
    label: String,
    value: String,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.weight(0.45f),
        )
        SelectionContainer(modifier = Modifier.weight(0.55f)) {
            Text(
                text = value,
                style = MaterialTheme.typography.bodySmall,
            )
        }
    }
}

@Composable
private fun CopyableInfoRow(
    label: String,
    value: String,
    copyValue: String?,
    copyDescription: String,
    stateKey: String,
    monospace: Boolean = false,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
    ) {
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
        ) {
            Text(
                text = label,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            SelectionContainer {
                Text(
                    text = value,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = if (monospace) FontFamily.Monospace else FontFamily.Default,
                )
            }
        }
        CopyIconButton(
            text = copyValue.orEmpty(),
            description = copyDescription,
            stateKey = stateKey,
            enabled = copyValue != null,
        )
    }
}

@Composable
private fun CopyIconButton(
    text: String,
    description: String,
    stateKey: String,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    var copied by rememberSaveable(stateKey) { mutableStateOf(false) }
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    IconButton(
        onClick = {
            clipboard.setText(AnnotatedString(text))
            copied = true
        },
        enabled = enabled,
        modifier = modifier.size(LocalAragentDimensTokens.current.touchTarget),
    ) {
        Icon(
            imageVector = if (copied) Icons.Outlined.Check else AragentIcons.Outlined.ContentCopy,
            contentDescription = if (copied) {
                stringResource(R.string.copied)
            } else {
                description
            },
            modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
        )
    }
}

@Composable
private fun EmptySheetMessage(
    title: String,
    body: String,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = LocalAragentSpacingTokens.current.lg),
        verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
    ) {
        Text(
            text = title,
            style = MaterialTheme.typography.titleSmall,
        )
        Text(
            text = body,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun connectionLabel(state: AgentChatUiState): String = when {
    state.connecting -> stringResource(R.string.session_info_connecting)
    state.connected -> stringResource(R.string.session_info_connected)
    else -> stringResource(R.string.session_info_disconnected)
}

private data class TimelineCounts(
    val userMessages: Int,
    val assistantMessages: Int,
    val tools: Int,
    val failedTools: Int,
    val truncatedTools: Int,
) {
    companion object {
        fun from(timeline: List<ChatTimelineItem>): TimelineCounts {
            var user = 0
            var assistant = 0
            var tools = 0
            var failed = 0
            var truncated = 0
            timeline.forEach { entry ->
                when (entry) {
                    is ChatTimelineItem.Message -> when (entry.message.role) {
                        "user" -> user++
                        "assistant" -> assistant++
                    }
                    is ChatTimelineItem.Tool -> {
                        tools++
                        if (entry.tool.isError && !entry.tool.isBenignSkip()) failed++
                        if (entry.tool.truncated) truncated++
                    }
                    is ChatTimelineItem.BashResult -> Unit
                }
            }
            return TimelineCounts(
                userMessages = user,
                assistantMessages = assistant,
                tools = tools,
                failedTools = failed,
                truncatedTools = truncated,
            )
        }
    }
}

private fun formatSessionBytes(bytes: Long): String = when {
    bytes < 1024 -> "$bytes B"
    bytes < 1024 * 1024 -> "%.1f KB".format(bytes / 1024.0)
    bytes < 1024 * 1024 * 1024 -> "%.1f MB".format(bytes / (1024.0 * 1024))
    else -> "%.1f GB".format(bytes / (1024.0 * 1024 * 1024))
}
