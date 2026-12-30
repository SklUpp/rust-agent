package dev.aragent.agent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.selection.selectable
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.clickable
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.RadioButtonDefaults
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
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.Alignment
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.tnum
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.isBenignSkip
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.SearchField
import dev.aragent.core.ui.SheetSectionHeader
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.AragentCopyButton
import dev.aragent.core.ui.AragentMenuItem
import dev.aragent.core.ui.ListRowItem
import dev.aragent.core.ui.LoadingRow
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.formatCompactCount
import dev.aragent.core.ui.formatCost
import dev.aragent.core.ui.formatRelativeAge
import dev.aragent.core.ui.formatSessionSize
import dev.aragent.core.ui.formatSessionTime
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

import dev.aragent.core.chatui.ApprovalArgsPreview
import dev.aragent.core.ui.LeftStripe
import dev.aragent.core.ui.AragentAlertDialog
import dev.aragent.core.ui.stripeAwareShape
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.systemFontWeightAdjustment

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
        style = MaterialTheme.typography.labelSmall.tnum,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        maxLines = 1,
    )
}

/**
 * Shared container for approval/ask prompt cards and their folded rows:
 * surfaceContainerHigh fill on the stripe-aware shape, an optional warning
 * [LeftStripe] while awaiting, and the shared outer-sm + inner-sm padding
 * (net 16dp to the title; stripe-to-text gap is the inner sm). Clickable use clips the ripple to the shape.
 */
@Composable
private fun PromptCardShell(
    showStripe: Boolean = true,
    stripeColor: Color? = null,
    onClick: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    val shape = stripeAwareShape(active = showStripe)
    val statusColors = LocalStatusColors.current
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = MaterialTheme.colorScheme.onSurface,
        shape = shape,
        modifier = modifier
            .fillMaxWidth()
            .padding(
                horizontal = LocalAragentSpacingTokens.current.sm,
                vertical = LocalAragentSpacingTokens.current.dense,
            )
            .then(
                if (onClick != null) {
                    Modifier.clip(shape).clickable { onClick() }
                } else {
                    Modifier
                },
            ),
    ) {
        Box(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(
                        // sm to the stripe (user QA: xs(4dp) read cramped
                        // against the stripe; matches ThinkingBlock's 8dp).
                        horizontal = LocalAragentSpacingTokens.current.sm,
                        vertical = LocalAragentSpacingTokens.current.sm,
                    ),
                verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
                content = content,
            )
            if (showStripe) {
                // Overlay with matchParentSize: no intrinsic measurement of
                // the child tree.
                Box(modifier = Modifier.matchParentSize()) {
                    LeftStripe(
                        color = stripeColor ?: statusColors.warning,
                        modifier = Modifier.align(Alignment.CenterStart),
                    )
                }
            }
        }
    }
}

/**
 * Vertical drag distance that collapses an expanded prompt card header.
 * Uses the existing 48dp touch-target token as the standard's collapse
 * swipe threshold (design standard §9; no separate drag-threshold token
 * exists in the theme).
 */
@Composable
private fun rememberPromptCollapseThresholdPx(): Float {
    val threshold = LocalAragentDimensTokens.current.touchTarget
    return with(LocalDensity.current) { threshold.toPx() }
}

/** Swipe-down on a prompt header: accumulate downward drag past [thresholdPx]. */
private fun Modifier.promptCardCollapseSwipe(
    thresholdPx: Float,
    onCollapse: () -> Unit,
): Modifier = pointerInput(thresholdPx) {
    var accumulated = 0f
    detectVerticalDragGestures(
        onDragStart = { accumulated = 0f },
        onDragEnd = { accumulated = 0f },
        onDragCancel = { accumulated = 0f },
        onVerticalDrag = { change, dragAmount ->
            accumulated += dragAmount
            if (accumulated >= thresholdPx) {
                change.consume()
                accumulated = 0f
                onCollapse()
            }
        },
    )
}

/** Compact one-line strip shown after an Ask/Approval card is collapsed. */
@Composable
private fun CollapsedPromptStrip(
    icon: ImageVector,
    iconTint: Color,
    title: String,
    onExpand: () -> Unit,
) {
    val fontWeightAdjustment = systemFontWeightAdjustment()
    PromptCardShell(onClick = onExpand) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = LocalAragentDimensTokens.current.touchTarget),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = iconTint,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
            )
            Text(
                text = title,
                style = MaterialTheme.typography.titleSmall,
                fontWeight = normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Icon(
                imageVector = AragentIcons.Outlined.ExpandMore,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
            )
        }
    }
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
    val fontWeightAdjustment = systemFontWeightAdjustment()
    PromptCardShell(onClick = onClick) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
        ) {
            Icon(
                imageVector = AragentIcons.Outlined.Security,
                contentDescription = null,
                tint = statusColors.warning,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = approval.tool.ifBlank { stringResource(R.string.approval_required) },
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment),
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
    val fontWeightAdjustment = systemFontWeightAdjustment()
    PromptCardShell(
        stripeColor = if (ask.cancelled) MaterialTheme.colorScheme.error else null,
        onClick = onClick,
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
        ) {
            Icon(
                imageVector = AragentIcons.AutoMirrored.Outlined.Chat,
                contentDescription = null,
                tint = if (ask.cancelled) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = stringResource(R.string.ask_required),
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment),
                    color = if (ask.cancelled) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface,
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
            // Cards+Cleanup (owner/package 8): no waiting-age tag on
            // the folded Ask row in the timeline (sheet card is clean
            // already; approval rows keep their tag).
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
    onRespond: (ApprovalChoice, String?) -> Unit,
    queuePosition: Int = 1,
    queueTotal: Int = 1,
    receiptMode: Boolean = false,
    onDismiss: () -> Unit = {},
    onStopAll: () -> Unit = {},
) {
    val statusColors = LocalStatusColors.current
    val fontWeightAdjustment = systemFontWeightAdjustment()
    val haptic = LocalHapticFeedback.current
    val collapseThresholdPx = rememberPromptCollapseThresholdPx()
    var minimized by rememberSaveable(approval.requestId) { mutableStateOf(false) }
    var denyReason by rememberSaveable(approval.requestId) { mutableStateOf("") }
    val accent =
        if (receiptMode) {
            statusColors.success
        } else if (approval.tier == ApprovalTier.ActionRequired) {
            statusColors.error
        } else {
            statusColors.warning
        }
    val compactTitle = approval.tool.ifBlank { stringResource(R.string.approval_required) }
    if (minimized && !receiptMode) {
        CollapsedPromptStrip(
            icon = AragentIcons.Outlined.Security,
            iconTint = accent,
            title = compactTitle,
            onExpand = { minimized = false },
        )
        return
    }
    PromptCardShell(
        stripeColor = accent,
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
                modifier = Modifier
                    .fillMaxWidth()
                    .then(
                        if (!receiptMode) {
                            Modifier.promptCardCollapseSwipe(collapseThresholdPx) { minimized = true }
                        } else {
                            Modifier
                        },
                    ),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
            ) {
                Icon(
                    imageVector = if (receiptMode) Icons.Outlined.Check else AragentIcons.Outlined.Security,
                    contentDescription = null,
                    tint = accent,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                )
                Text(
                    text = approval.tool.ifBlank { stringResource(R.string.approval_required) },
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment),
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
                if (!receiptMode) {
                    IconButton(onClick = onDismiss, enabled = !submitting) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = stringResource(R.string.approval_dismiss),
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                        )
                    }
                }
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
            if (approval.origin != null) {
                Text(
                    text = stringResource(R.string.approval_origin_subagent, approval.origin),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (approval.tier == ApprovalTier.ActionRequired && !receiptMode) {
                Text(
                    text = stringResource(R.string.approval_action_required),
                    style = MaterialTheme.typography.labelSmall,
                    color = statusColors.error,
                    maxLines = 1,
                )
            }
            if (approval.alwaysPatterns.isNotEmpty() && !receiptMode) {
                Text(
                    text = stringResource(R.string.approval_always_scope),
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Text(
                    text = approval.alwaysPatterns.joinToString(", "),
                    style = AragentMono.labelStyle(),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (approval.callId.isNotBlank()) {
                var detailsExpanded by rememberSaveable(approval.requestId) { mutableStateOf(false) }
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
                        .clip(MaterialTheme.shapes.small)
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
                        style = AragentMono.labelStyle(),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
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
                Column(
                    modifier = Modifier.fillMaxWidth(),
                    verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                ) {
                    OutlinedTextField(
                        value = denyReason,
                        onValueChange = { denyReason = it },
                        label = { Text(stringResource(R.string.approval_deny_reason_hint)) },
                        singleLine = true,
                        enabled = !submitting,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    // 360dp-safe two-tier actions: Deny/Allow share the
                    // primary row; the longer Allow-always action gets its
                    // own full-width tier instead of squeezing three
                    // equal-weight labels into one line.
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                    ) {
                        OutlinedButton(
                            onClick = {
                                haptic.performHapticFeedback(HapticFeedbackType.Confirm)
                                onRespond(ApprovalChoice.DENY, denyReason)
                            },
                            enabled = !submitting,
                            modifier = Modifier.weight(1f),
                        ) {
                            Text(stringResource(R.string.approval_deny))
                        }
                        Button(
                            onClick = {
                                haptic.performHapticFeedback(HapticFeedbackType.Confirm)
                                onRespond(ApprovalChoice.ALLOW, null)
                            },
                            enabled = !submitting,
                            modifier = Modifier.weight(1f),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = MaterialTheme.colorScheme.primary,
                                contentColor = MaterialTheme.colorScheme.onPrimary,
                            ),
                        ) {
                            Text(stringResource(R.string.approval_allow))
                        }
                    }
                    if (approval.alwaysPatterns.isNotEmpty()) {
                        OutlinedButton(
                            onClick = {
                                haptic.performHapticFeedback(HapticFeedbackType.Confirm)
                                onRespond(ApprovalChoice.ALLOW_ALWAYS, null)
                            },
                            enabled = !submitting,
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text(stringResource(R.string.approval_allow_always))
                        }
                    }
                    if (queueTotal > 1) {
                        TextButton(
                            onClick = {
                                haptic.performHapticFeedback(HapticFeedbackType.Confirm)
                                onStopAll()
                            },
                            enabled = !submitting,
                        ) {
                            Text(stringResource(R.string.approval_stop_all))
                        }
                    }
                }
            }
    }
}

private fun askSelectionsSaver() = listSaver<Map<String, List<String>>, Any>(
    save = { value -> value.flatMap { (id, chosen) -> listOf<Any>(id, chosen) } },
    restore = { saved ->
        @Suppress("UNCHECKED_CAST")
        saved.chunked(2)
            .filter { it.size == 2 }
            .associate { (id, chosen) -> (id as String) to (chosen as List<String>) }
    },
)

private fun askCustomsSaver() = listSaver<Map<String, String>, Any>(
    save = { value -> value.flatMap { (id, text) -> listOf<Any>(id, text) } },
    restore = { saved ->
        saved.chunked(2)
            .filter { it.size == 2 }
            .associate { (id, text) -> (id as String) to (text as String) }
    },
)

private fun askCustomSelectedSaver() = listSaver<Set<String>, Any>(
    save = { value -> value.toList() },
    restore = { saved -> saved.filterIsInstance<String>().toSet() },
)

/**
 * Modal bottom sheet wrapping the interactive [AskCard] (prototype
 * `modal-backdrop bottom-sheet` + `ask-sheet-body`): the active ask
 * presents here instead of inline; dismissing collapses to the folded
 * timeline row without cancelling (the engine keeps waiting, drafts
 * survive via AskCard's rememberSaveable state). imePadding keeps the
 * focused custom/free-text field and the Cancel/Answer row visible
 * above the keyboard.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun AskSheet(
    ask: UiAsk,
    error: String?,
    submitting: Boolean,
    onRespond: (List<UiAskAnswer>, Boolean) -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding(),
        ) {
            AskCard(
                ask = ask,
                error = error,
                submitting = submitting,
                onRespond = onRespond,
                modal = true,
            )
        }
    }
}

/** Whether the ask body renders: always in modal (sheet) mode, otherwise
 *  only while the feed card is expanded. Pure so the gating stays
 *  unit-testable. */
internal fun askCardBodyVisible(modal: Boolean, expanded: Boolean): Boolean =
    modal || expanded

/**
 * Interactive `ask` prompt card (engine `ask.requested`): one selectable
 * option set per question (radio, or checkbox when `multi`). Questions
 * with options also get a custom-answer option (same radio/checkbox
 * plus a text input shown while selected); questions without options
 * are free-text areas. Answering submits via `ask.respond`; cancel
 * dismisses.
 * [modal] (bottom-sheet presentation) drops the collapsible header:
 * no chevron, no tap-to-fold, body always visible. Feed presentation
 * keeps the expand/collapse affordance.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun AskCard(
    ask: UiAsk,
    error: String?,
    submitting: Boolean,
    onRespond: (List<UiAskAnswer>, Boolean) -> Unit,
    modal: Boolean = false,
) {
    var selections by rememberSaveable(
        ask.requestId,
        stateSaver = askSelectionsSaver(),
    ) { mutableStateOf<Map<String, List<String>>>(emptyMap()) }
    var customs by rememberSaveable(
        ask.requestId,
        stateSaver = askCustomsSaver(),
    ) { mutableStateOf<Map<String, String>>(emptyMap()) }
    var customSelectedIds by rememberSaveable(
        ask.requestId,
        stateSaver = askCustomSelectedSaver(),
    ) { mutableStateOf<Set<String>>(emptySet()) }
    var expanded by rememberSaveable(ask.requestId) { mutableStateOf(true) }
    var minimized by rememberSaveable(ask.requestId) { mutableStateOf(false) }
    // Package 8 (owner): numbered question tabs (tap jumps to question).
    var activeQuestionIndex by rememberSaveable(ask.requestId) { mutableIntStateOf(0) }
    val questionListState = rememberScrollState()
    val questionTabState = rememberScrollState()
    val collapseThresholdPx = rememberPromptCollapseThresholdPx()
    val requiredTitle = stringResource(R.string.ask_required)
    val compactTitle = ask.questions.firstOrNull()
        ?.let { it.header.ifBlank { it.question } }
        .orEmpty()
        .ifBlank { requiredTitle }
    val fontWeightAdjustment = systemFontWeightAdjustment()
    val bodyVisible = askCardBodyVisible(modal, expanded)
    val recommendedSuffix = stringResource(R.string.ask_recommended_suffix)
    val allAnswered = ask.questions.all { question ->
        isAskQuestionAnswered(
            question,
            selections[question.id].orEmpty(),
            question.id in customSelectedIds,
            customs[question.id].orEmpty(),
        )
    }
    val focusManager = LocalFocusManager.current
    val hapticFeedback = LocalHapticFeedback.current
    // Focused answer fields inside the capped scroll column must scroll
    // into view when the IME opens (root column imePadding only shrinks
    // the viewport; it does not scroll the field above the keyboard).
    val answerScope = rememberCoroutineScope()
    // Cards+Cleanup (package 8): tab sync follows manual scrolling —
    // each question header records its offset in the scroll column;
    // the active tab is the last header at or above the viewport top
    // (+8px slack). Tab taps still jump by the same offsets.
    var questionOffsets by remember(ask.requestId) { mutableStateOf<List<Int>>(emptyList()) }
    val syncingFromScroll = remember(ask.requestId) { mutableStateOf(false) }
    LaunchedEffect(questionListState, ask.questions.size) {
        snapshotFlow { questionListState.value }
            .collect { scrollPx ->
                if (syncingFromScroll.value) return@collect
                val offsets = questionOffsets
                if (offsets.size != ask.questions.size) return@collect
                val current = offsets.indexOfLast { scrollPx + ASK_TAB_SYNC_SLACK_PX >= it }.coerceAtLeast(0)
                if (current != activeQuestionIndex) activeQuestionIndex = current
            }
    }
    fun jumpToQuestion(index: Int) {
        activeQuestionIndex = index
        val target = questionOffsets.getOrNull(index)
        answerScope.launch {
            syncingFromScroll.value = true
            try {
                questionListState.animateScrollTo(target ?: index * ASK_QUESTION_SCROLL_STEP_PX)
            } finally {
                syncingFromScroll.value = false
                // Re-sync once: a scroll emission landing exactly on
                // flag reset must not leave the tab on a neighbor.
                val offsets = questionOffsets
                if (offsets.size == ask.questions.size) {
                    val current = offsets.indexOfLast {
                        questionListState.value + ASK_TAB_SYNC_SLACK_PX >= it
                    }.coerceAtLeast(0)
                    // Keep the tapped tab when the column could not
                    // scroll far enough (short trailing question).
                    if (current != activeQuestionIndex &&
                        offsets[activeQuestionIndex].let { questionListState.value + ASK_TAB_SYNC_SLACK_PX >= it }
                    ) {
                        activeQuestionIndex = current
                    }
                }
            }
        }
    }
    LaunchedEffect(ask.requestId) {
        focusManager.clearFocus()
        hapticFeedback.performHapticFeedback(HapticFeedbackType.TextHandleMove)
    }
    if (minimized && modal) {
        CollapsedPromptStrip(
            icon = AragentIcons.AutoMirrored.Outlined.Chat,
            iconTint = if (ask.cancelled) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface,
            title = compactTitle,
            onExpand = { minimized = false },
        )
        return
    }
    PromptCardShell(
        stripeColor = if (ask.cancelled) MaterialTheme.colorScheme.error else null,
    ) {
        // Scrollable answers (capped); Cancel/Answer row below stays pinned.
        Column(
            modifier = Modifier
                .weight(1f, fill = false)
                .fillMaxWidth()
                .heightIn(max = 420.dp)
                .verticalScroll(questionListState),
            verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
                    .clip(MaterialTheme.shapes.small)
                    .then(
                        if (modal) {
                            Modifier.promptCardCollapseSwipe(collapseThresholdPx) { minimized = true }
                        } else {
                            Modifier.clickable { expanded = !expanded }
                        },
                    ),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
            ) {
                Icon(
                    imageVector = AragentIcons.AutoMirrored.Outlined.Chat,
                    contentDescription = null,
                    tint = if (ask.cancelled) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                )
                Text(
                    text = stringResource(R.string.ask_required),
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment),
                    color = if (ask.cancelled) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = stringResource(R.string.ask_questions_count, ask.questions.size),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                if (!modal) {
                    Icon(
                        imageVector = if (expanded) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                        contentDescription = null,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                    )
                }
                if (submitting) {
                    CircularProgressIndicator(modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm), strokeWidth = 2.dp)
                }
            }
            if (bodyVisible && ask.questions.size > 1) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(questionTabState)
                        .padding(bottom = LocalAragentSpacingTokens.current.xs),
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                ) {
                    ask.questions.forEachIndexed { index, question ->
                        val tabLabel = (index + 1).toString()
                        val answered = (question.id in selections && selections[question.id].orEmpty().isNotEmpty()) ||
                            question.id in customSelectedIds
                        Box(
                            modifier = Modifier
                                .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
                                .clip(RoundedCornerShape(8.dp))
                                .background(
                                    if (index == activeQuestionIndex) {
                                        MaterialTheme.colorScheme.surfaceContainerHighest
                                    } else {
                                        MaterialTheme.colorScheme.surfaceContainerLow
                                    },
                                )
                                .clickable { jumpToQuestion(index) }
                                .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.xs),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                text = if (answered) "$tabLabel ✓" else tabLabel,
                                style = MaterialTheme.typography.labelLarge,
                                color = if (index == activeQuestionIndex) {
                                    MaterialTheme.colorScheme.onSurface
                                } else {
                                    MaterialTheme.colorScheme.onSurfaceVariant
                                },
                                softWrap = false,
                            )
                        }
                    }
                }
            }
            if (bodyVisible) {
            ask.questions.forEachIndexed { index, question ->
                // Record this question's offset (header row anchor)
                // for tab sync/jump; header may be blank, so the
                // question text carries the anchor when present.
                val anchorModifier = Modifier.onGloballyPositioned { coordinates ->
                    val y = coordinates.positionInParent().y.toInt()
                    questionOffsets = questionOffsets.mapIndexed { i, existing ->
                        if (i == index) y else existing
                    }.let { if (it.size == ask.questions.size) it else List(ask.questions.size) { q ->
                        questionOffsets.getOrNull(q) ?: y
                    } }
                }
                if (question.header.isNotBlank()) {
                    Text(
                        text = question.header,
                        style = MaterialTheme.typography.labelMedium,
                        color = LocalStatusColors.current.warning,
                        modifier = anchorModifier,
                    )
                }
                Text(
                    text = question.question,
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment),
                    modifier = if (question.header.isBlank()) anchorModifier else Modifier,
                )
                if (question.hint.isNotBlank()) {
                    Text(
                        text = question.hint,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                question.options.forEachIndexed { index, option ->
                    val selected = option.label in selections[question.id].orEmpty()
                    // Display only: submitted/stored value stays the raw option.label.
                    val displayLabel = stripMarkdownLite(option.label)
                    AskOptionRow(
                        multi = question.multi,
                        selected = selected,
                        enabled = !submitting && !ask.cancelled,
                        title = displayLabel +
                            if (question.recommended == index) recommendedSuffix else "",
                        description = option.description.takeIf { it.isNotBlank() },
                        preview = option.preview.takeIf { it.isNotBlank() },
                        onSelect = {
                            val current = selections[question.id].orEmpty()
                            selections = selections + (
                                question.id to if (question.multi) {
                                    if (selected) current - option.label else current + option.label
                                } else {
                                    listOf(option.label)
                                }
                                )
                            if (!question.multi) {
                                customSelectedIds = customSelectedIds - question.id
                            }
                        },
                    )
                }
                if (question.options.isEmpty()) {
                    // Free-text question: textarea answer (prototype q3).
                    val questionBringIntoViewRequester = remember(question.id) { BringIntoViewRequester() }
                    OutlinedTextField(
                        value = customs[question.id].orEmpty(),
                        onValueChange = { text -> customs = customs + (question.id to text) },
                        label = { Text(stringResource(R.string.ask_other)) },
                        modifier = Modifier
                            .fillMaxWidth()
                            .bringIntoViewRequester(questionBringIntoViewRequester)
                            .onFocusChanged { state ->
                                if (state.isFocused) {
                                    answerScope.launch { questionBringIntoViewRequester.bringIntoView() }
                                }
                            },
                        enabled = !submitting && !ask.cancelled,
                        minLines = 3,
                        // Long free text wraps (capped) instead of scrolling.
                        singleLine = false,
                        maxLines = 4,
                    )
                } else {
                    AskCustomOption(
                        multi = question.multi,
                        selected = question.id in customSelectedIds,
                        enabled = !submitting && !ask.cancelled,
                        text = customs[question.id].orEmpty(),
                        onSelect = {
                            customSelectedIds = if (question.multi) {
                                if (question.id in customSelectedIds) {
                                    customSelectedIds - question.id
                                } else {
                                    customSelectedIds + question.id
                                }
                            } else {
                                // Radio semantics: custom replaces any ready pick.
                                selections = selections - question.id
                                customSelectedIds + question.id
                            }
                        },
                        onTextChange = { text -> customs = customs + (question.id to text) },
                    )
                }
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
                    enabled = !submitting && !ask.cancelled,
                    modifier = Modifier.weight(1f),
                ) {
                    Text(stringResource(R.string.ask_cancel))
                }
                Button(
                    onClick = {
                        onRespond(
                            ask.questions.map { question ->
                                buildUiAskAnswer(
                                    question,
                                    selections[question.id].orEmpty(),
                                    question.id in customSelectedIds,
                                    customs[question.id].orEmpty(),
                                )
                            },
                            false,
                        )
                    },
                    enabled = allAnswered && !submitting && !ask.cancelled,
                    modifier = Modifier.weight(1f),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = MaterialTheme.colorScheme.primary,
                        contentColor = MaterialTheme.colorScheme.onPrimary,
                    ),
                ) {
                    Text(stringResource(R.string.ask_answer))
                }
            }
    }
}

/**
 * Shared selectable option row for the Ask sheet: radio/checkbox control
 * plus a label column, with an optional [detail] slot below the row (the
 * custom-answer input). Ready options and the custom option render through
 * this one layout/click path; selection policy stays with the callers.
 */
@Composable
private fun AskOptionRow(
    multi: Boolean,
    selected: Boolean,
    enabled: Boolean,
    title: String,
    onSelect: () -> Unit,
    description: String? = null,
    preview: String? = null,
    detail: (@Composable () -> Unit)? = null,
) {
    Column(verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .selectable(
                    selected = selected,
                    enabled = enabled,
                    role = if (multi) Role.Checkbox else Role.RadioButton,
                ) { onSelect() },
            // Top-aligned to the title's first line (user QA screenshot:
            // control centered across title+desc looked wrong).
            verticalAlignment = Alignment.Top,
        ) {
            // Compact control box: RadioButton's 48dp layout pushed option
            // text far right; Row selectable keeps the full-row tap target.
            Box(
                modifier = Modifier
                    .size(LocalAragentDimensTokens.current.iconMd)
                    .padding(top = LocalAragentSpacingTokens.current.xxs),
                contentAlignment = Alignment.Center,
            ) {
                if (multi) {
                    Checkbox(
                        checked = selected,
                        onCheckedChange = null,
                        colors = CheckboxDefaults.colors(
                            checkedColor = MaterialTheme.colorScheme.primary,
                            uncheckedColor = MaterialTheme.colorScheme.onSurfaceVariant,
                            checkmarkColor = MaterialTheme.colorScheme.onPrimary,
                            disabledCheckedColor = MaterialTheme.colorScheme.onSurfaceVariant,
                            disabledUncheckedColor = MaterialTheme.colorScheme.outline,
                            disabledIndeterminateColor = MaterialTheme.colorScheme.onSurfaceVariant,
                        ),
                    )
                } else {
                    RadioButton(
                        selected = selected,
                        onClick = null,
                        colors = RadioButtonDefaults.colors(
                            selectedColor = MaterialTheme.colorScheme.primary,
                            unselectedColor = MaterialTheme.colorScheme.onSurfaceVariant,
                            disabledSelectedColor = MaterialTheme.colorScheme.onSurfaceVariant,
                            disabledUnselectedColor = MaterialTheme.colorScheme.outline,
                        ),
                    )
                }
            }
            Column(
                modifier = Modifier
                    .weight(1f)
                    .padding(start = LocalAragentSpacingTokens.current.xs),
            ) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.bodyMedium,
                )
                if (description != null) {
                    Text(
                        text = description,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (preview != null) {
                    Text(
                        text = preview,
                        style = AragentMono.bodyStyle(),
                    )
                }
            }
        }
        detail?.invoke()
    }
}

/**
 * Custom-answer option row for questions with ready options: the shared
 * [AskOptionRow] plus, while selected, a text input (auto-focused when the
 * user selects it, not on a restored selection) with a validation hint
 * when blank. Label/placeholder/hints come from `ask_custom_*` strings.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun AskCustomOption(
    multi: Boolean,
    selected: Boolean,
    enabled: Boolean,
    text: String,
    onSelect: () -> Unit,
    onTextChange: (String) -> Unit,
) {
    val focusRequester = remember { FocusRequester() }
    val bringIntoViewRequester = remember { BringIntoViewRequester() }
    val scope = rememberCoroutineScope()
    // A restored selection (initial composition) must not steal focus; only
    // a false->true transition requests it. If the field is not laid out
    // yet, requestFocus() returns false and pendingFocus retries the
    // request from onGloballyPositioned once layout lands.
    var wasSelected by remember { mutableStateOf(selected) }
    var pendingFocus by remember { mutableStateOf(false) }
    LaunchedEffect(selected) {
        val becameSelected = selected && !wasSelected
        wasSelected = selected
        if (!selected) {
            pendingFocus = false
        } else if (becameSelected) {
            pendingFocus = !focusRequester.requestFocus()
        }
    }
    AskOptionRow(
        multi = multi,
        selected = selected,
        enabled = enabled,
        title = stringResource(R.string.ask_custom_answer),
        onSelect = onSelect,
        detail = {
            if (selected) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = LocalAragentDimensTokens.current.iconMd + LocalAragentSpacingTokens.current.xs),
                    verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
                ) {
                    val invalid = text.isBlank()
                    OutlinedTextField(
                        value = text,
                        onValueChange = onTextChange,
                        placeholder = { Text(stringResource(R.string.ask_custom_placeholder)) },
                        modifier = Modifier
                            .fillMaxWidth()
                            .focusRequester(focusRequester)
                            .bringIntoViewRequester(bringIntoViewRequester)
                            .onFocusChanged { state ->
                                if (state.isFocused) {
                                    scope.launch { bringIntoViewRequester.bringIntoView() }
                                }
                            }
                            .onGloballyPositioned {
                                if (pendingFocus && focusRequester.requestFocus()) {
                                    pendingFocus = false
                                }
                            },
                        enabled = enabled,
                        isError = invalid,
                        // Multiline: long custom text wraps inside the field
                        // (indented detail slot below the check/radio row, so
                        // wrapped lines never underlap the control icon)
                        // instead of scrolling horizontally.
                        singleLine = false,
                        maxLines = 4,
                    )
                    if (invalid) {
                        Text(
                            text = stringResource(
                                if (multi) R.string.ask_custom_hint_multi else R.string.ask_custom_hint_single,
                            ),
                            color = MaterialTheme.colorScheme.error,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                }
            }
        },
    )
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
    onRespond: (ApprovalChoice, String?) -> Unit,
) {
    val haptic = LocalHapticFeedback.current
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
        OutlinedButton(
            onClick = {
                haptic.performHapticFeedback(HapticFeedbackType.Confirm)
                onRespond(ApprovalChoice.DENY, null)
            },
            enabled = !submitting,
            modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
        ) {
            Text(stringResource(R.string.approval_deny))
        }
        FilledTonalButton(
            onClick = {
                haptic.performHapticFeedback(HapticFeedbackType.Confirm)
                onRespond(ApprovalChoice.ALLOW, null)
            },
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
    onOpenSessionInfo: (UiSession) -> Unit,
) {
    var query by rememberSaveable { mutableStateOf("") }
    var currentFolderOnly by rememberSaveable { mutableStateOf(false) }
    var deleteTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var renameTargetId by rememberSaveable { mutableStateOf<String?>(null) }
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
        containerColor = MaterialTheme.colorScheme.background,
    ) {
        val error = state.error
        // Fixed tall height: switching the folder filter with few matches
        // keeps the sheet pinned at the top and shows empty space where
        // the missing rows would be, instead of shrinking the sheet down.
        LazyColumn(
            modifier = Modifier
                .fillMaxWidth()
                .fillMaxHeight(SESSIONS_SHEET_HEIGHT_FRACTION)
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
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconButton),
                            )
                        }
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
                SearchField(
                    value = query,
                    onValueChange = { query = it },
                    placeholder = stringResource(R.string.sessions_search_hint),
                    clearDescription = stringResource(R.string.sessions_clear_search),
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
                    )
                    FilterChip(
                        selected = useCurrentFolder,
                        onClick = { currentFolderOnly = true },
                        enabled = canFilterCurrentFolder,
                        label = { Text(stringResource(R.string.sessions_filter_current)) },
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
                            SheetSectionHeader(title = stringResource(headerRes))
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
                                    onRename = { renameTargetId = session.id },
                                    onDelete = { deleteTargetId = session.id },
                                    onInfo = { onOpenSessionInfo(session) },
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
    val target = state.sessions.firstOrNull { it.id == deleteTargetId }
    if (target != null) {
        DeleteSessionDialog(
            session = target,
            canDelete = canMutate,
            onConfirm = {
                deleteTargetId = null
                viewModel.deleteSession(target.id)
            },
            onDismiss = { deleteTargetId = null },
        )
    }
    val rename = state.sessions.firstOrNull { it.id == renameTargetId }
    if (rename != null) {
        val initialTitle = rename.title.trim().ifBlank {
            workspaceDisplayName(rename.workspace).ifBlank { shortSessionId(rename.id) }
        }
        RenameSessionDialog(
            session = rename,
            initialTitle = initialTitle,
            onConfirm = { newTitle ->
                renameTargetId = null
                viewModel.renameSession(rename.id, newTitle)
            },
            onDismiss = { renameTargetId = null },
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
    onInfo: () -> Unit,
    onRename: () -> Unit,
    onDelete: () -> Unit,
) {
    val workspace = session.workspace.trim()
    val title = session.title.trim().ifBlank {
        workspaceDisplayName(workspace).ifBlank { shortSessionId(session.id) }
    }
    // Short workspace name in the row; the full path is only in the
    // session-info block opened from the row menu (`onInfo`).
    val subtitle = workspaceDisplayName(workspace)
        .ifBlank { stringResource(R.string.sessions_workspace_unknown) }
    val age = formatRelativeAge(
        LocalContext.current.resources,
        session.lastActivityAt ?: session.createdAt,
    ) ?: stringResource(R.string.sessions_unknown_time)
    val size = session.fileSizeBytes?.let { formatSessionSize(it) }
    val rawModel = session.model.trim().ifBlank {
        if (isCurrent) currentModel.trim() else ""
    }
    var menuOpen by remember(session.id) { mutableStateOf(false) }
    val statusColors = LocalStatusColors.current
    val openDescription = stringResource(R.string.sessions_open_description, title)
    // Current session is shown by tone + stripe only (ListRowItem):
    // no "current" badge, no chevron marker.
    ListRowItem(
        title = title,
        subtitle = subtitle,
        meta = rawModel.takeIf { it.isNotBlank() },
        selected = isCurrent,
        enabled = canOpen,
        onClick = onOpen,
        onLongClick = { menuOpen = true },
        onClickLabel = openDescription,
        onLongClickLabel = stringResource(R.string.sessions_actions_label),
        trailing = {
            Column(horizontalAlignment = Alignment.End) {
                // Age and size sit at the top right of the block.
                Text(
                    text = listOfNotNull(age, size).joinToString(" · "),
                    style = MaterialTheme.typography.labelSmall.tnum,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                )
                Row(verticalAlignment = Alignment.CenterVertically) {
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
                    Box {
                        IconButton(onClick = { menuOpen = true }) {
                            Icon(
                                imageVector = Icons.Outlined.MoreVert,
                                contentDescription = stringResource(R.string.sessions_actions_label),
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconButton),
                            )
                        }
                        DropdownMenu(
                            expanded = menuOpen,
                            onDismissRequest = { menuOpen = false },
                        ) {
                            AragentMenuItem(
                                text = stringResource(R.string.sessions_action_open),
                                enabled = canOpen,
                                onClick = {
                                    menuOpen = false
                                    onOpen()
                                },
                            )
                            AragentMenuItem(
                                text = stringResource(R.string.session_info_title),
                                enabled = true,
                                onClick = {
                                    menuOpen = false
                                    onInfo()
                                },
                            )
                            AragentMenuItem(
                                text = stringResource(R.string.sessions_rename_title),
                                enabled = canRename,
                                onClick = {
                                    menuOpen = false
                                    onRename()
                                },
                            )
                            AragentMenuItem(
                                text = stringResource(R.string.sessions_delete_confirm),
                                enabled = canDelete,
                                destructive = true,
                                onClick = {
                                    menuOpen = false
                                    onDelete()
                                },
                            )
                        }
                    }
                }
            }
        },
    )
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
    AragentAlertDialog(
        title = stringResource(R.string.sessions_rename_title),
        onDismissRequest = onDismiss,
        confirmLabel = stringResource(R.string.sessions_rename_save),
        onConfirm = { onConfirm(trimmed) },
        confirmEnabled = trimmed.isNotEmpty(),
        dismissLabel = stringResource(R.string.cancel),
        content = {
            OutlinedTextField(
                value = title,
                onValueChange = { title = it },
                singleLine = true,
                placeholder = { Text(stringResource(R.string.sessions_rename_hint)) },
                modifier = Modifier.fillMaxWidth(),
            )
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
    AragentAlertDialog(
        title = stringResource(R.string.sessions_delete_title),
        onDismissRequest = onDismiss,
        text = message,
        confirmLabel = stringResource(R.string.sessions_delete_confirm),
        onConfirm = onConfirm,
        confirmEnabled = canDelete,
        confirmColor = if (canDelete) {
            MaterialTheme.colorScheme.error
        } else {
            MaterialTheme.colorScheme.onSurfaceVariant
        },
        dismissLabel = stringResource(R.string.cancel),
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SessionInfoSheet(
    state: AgentChatUiState,
    onDismiss: () -> Unit,
    session: UiSession? = null,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = MaterialTheme.colorScheme.background,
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
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconButton),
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
            val sessionEntry = state.sessions.firstOrNull { it.id == sessionId }
            // A non-current session picked in the sessions list shows its
            // own list-entry facts; the current session keeps the full
            // transcript/context/usage blocks below.
            val otherSession = session?.takeIf { it.id != sessionId }
            if (otherSession != null) {
                OtherSessionInfoBlock(otherSession)
            } else if (sessionId == null) {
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
                        monospace = true,
                    )
                    InfoRow(
                        label = stringResource(R.string.session_info_name),
                        value = sessionEntry?.title?.trim()?.takeIf { it.isNotEmpty() }
                            ?: workspaceDisplayName(state.sessionInfo.workspace)
                                .ifBlank { stringResource(R.string.session_info_not_recorded) },
                    )
                    val workspace = state.sessionInfo.workspace
                    CopyableInfoRow(
                        label = stringResource(R.string.session_info_workspace),
                        value = workspace.ifBlank {
                            stringResource(R.string.session_info_not_recorded)
                        },
                        copyValue = workspace.takeIf { it.isNotBlank() },
                        copyDescription = stringResource(R.string.session_info_copy_workspace),
                        monospace = true,
                    )
                    InfoRow(
                        label = stringResource(R.string.session_info_created),
                        value = formatSessionTime(state.sessionInfo.createdAt)
                            ?: stringResource(R.string.session_info_not_recorded),
                    )
                    sessionEntry?.lastActivityAt?.let { updatedAt ->
                        formatSessionTime(updatedAt)?.let { value ->
                            InfoRow(label = stringResource(R.string.chat_stats_updated), value = value)
                        }
                    }
                    sessionEntry?.fileSizeBytes?.let { bytes ->
                        InfoRow(
                            label = stringResource(R.string.chat_stats_size),
                            value = formatSessionSize(bytes) ?: "$bytes B",
                        )
                    }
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
                val currentSessionStats = sessionEntry
                val contextModel = state.model.takeIf { it.isNotBlank() }
                    ?: currentSessionStats?.model?.takeIf { it.isNotBlank() }
                val contextWindow = state.modelOptions.firstOrNull { option ->
                    contextModel != null && (
                        option.modelId == contextModel ||
                            option.label == contextModel ||
                            "${option.provider}/${option.modelId}" == contextModel
                    )
                }?.contextWindow?.takeIf { it > 0L }
                val contextPercent = state.contextPercent
                val contextUsedTokens = state.contextUsedTokens
                val contextBreakdown = state.contextBreakdown
                if (contextPercent != null || contextUsedTokens > 0L || contextBreakdown != null) {
                    SheetSection(title = stringResource(R.string.session_info_context_section)) {
                        contextPercent?.let { percent ->
                            val value = if (percent == 0 && contextUsedTokens > 0L) {
                                stringResource(R.string.chat_status_context_under_one)
                            } else {
                                stringResource(R.string.chat_status_context, percent.coerceAtLeast(0))
                            }
                            InfoRow(
                                label = stringResource(R.string.session_info_context_usage),
                                value = value,
                            )
                        }
                        if (contextUsedTokens > 0L || contextWindow != null) {
                            val used = formatCompactCount(contextUsedTokens)
                            val value = if (contextWindow != null) {
                                stringResource(
                                    R.string.session_info_context_tokens_value,
                                    used,
                                    formatCompactCount(contextWindow),
                                )
                            } else {
                                used
                            }
                            InfoRow(
                                label = stringResource(R.string.session_info_context_tokens),
                                value = value,
                            )
                        }
                        contextBreakdown?.let { breakdown ->
                            ContextBreakdownMeter(
                                breakdown = breakdown,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                }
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
                            cacheHitRatePercent(stats)?.let { rate ->
                                InfoRow(
                                    label = stringResource(R.string.chat_stats_cache_hit),
                                    value = "$rate%",
                                )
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
                    }
                }
            }
        }
    }
}

/** Info block for a non-current session picked from the sessions list:
 *  only the facts the list entry carries, in the same session block
 *  shape as the current session; the full workspace path is shown
 *  here (copyable), never in the list row. */
@Composable
@Suppress("FunctionNaming")
private fun OtherSessionInfoBlock(session: UiSession) {
    val workspace = session.workspace.trim()
    SheetSection(title = stringResource(R.string.session_info_session_section)) {
        if (session.corrupt) {
            InfoRow(
                label = stringResource(R.string.session_info_status),
                value = stringResource(R.string.sessions_corrupt),
            )
        }
        CopyableInfoRow(
            label = stringResource(R.string.session_info_session_id),
            value = session.id,
            copyValue = session.id,
            copyDescription = stringResource(R.string.session_info_copy_id),
            monospace = true,
        )
        InfoRow(
            label = stringResource(R.string.session_info_name),
            value = session.title.trim().ifBlank {
                workspaceDisplayName(workspace).ifBlank { shortSessionId(session.id) }
            },
        )
        CopyableInfoRow(
            label = stringResource(R.string.session_info_workspace),
            value = workspace.ifBlank { stringResource(R.string.session_info_not_recorded) },
            copyValue = workspace.takeIf { it.isNotBlank() },
            copyDescription = stringResource(R.string.session_info_copy_workspace),
            monospace = true,
        )
        InfoRow(
            label = stringResource(R.string.chat_stats_model),
            value = session.model.trim().ifBlank {
                stringResource(R.string.session_info_not_recorded)
            },
        )
        InfoRow(
            label = stringResource(R.string.session_info_created),
            value = formatSessionTime(session.createdAt)
                ?: stringResource(R.string.session_info_not_recorded),
        )
        InfoRow(
            label = stringResource(R.string.chat_stats_updated),
            value = session.lastActivityAt?.let { formatSessionTime(it) }
                ?: stringResource(R.string.session_info_not_recorded),
        )
        InfoRow(
            label = stringResource(R.string.chat_stats_size),
            value = session.fileSizeBytes?.let { formatSessionSize(it) ?: "$it B" }
                ?: stringResource(R.string.session_info_not_recorded),
        )
        InfoRow(
            label = stringResource(R.string.session_info_message_count),
            value = session.messageCount?.let { formatCompactCount(it) }
                ?: stringResource(R.string.session_info_not_recorded),
        )
    }
}

/** Pinned sessions-sheet height: the sheet stays near-full instead of
 *  shrinking onto the list when a folder filter matches few sessions. */
private const val SESSIONS_SHEET_HEIGHT_FRACTION = 0.92f

private const val CACHE_HIT_PERCENT_WHOLE = 100L

/** Session cache-hit percentage over uncached input + cache reads;
 *  null when both are zero (nothing to rate). */
internal fun cacheHitRatePercent(stats: UiSessionStats): Int? {
    val cacheRead = stats.cacheReadTokens ?: 0L
    val total = (stats.tokensIn ?: 0L) + cacheRead
    return if (total > 0L) (cacheRead * CACHE_HIT_PERCENT_WHOLE / total).toInt() else null
}

@Composable
private fun SheetSection(
    title: String,
    content: @Composable () -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs)) {
        SheetSectionHeader(title = title)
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
                    style = if (monospace) AragentMono.bodyStyle() else MaterialTheme.typography.bodySmall,
                )
            }
        }
        AragentCopyButton(
            text = copyValue.orEmpty(),
            contentDescription = copyDescription,
            copiedDescription = stringResource(R.string.copied),
            enabled = copyValue != null,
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

/** Approximate px step between ask questions used by numbered-tab jumps. */
private const val ASK_QUESTION_SCROLL_STEP_PX = 240

/** Slack (px) when matching scroll position to a question-tab offset. */
private const val ASK_TAB_SYNC_SLACK_PX = 8
