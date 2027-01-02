package dev.aragent.core.chatui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.TextButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMotion
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.rememberReduceMotion

/** Four-state indicator mapping from the chat status kind. */
internal fun composerIndicatorState(statusKind: ChatStatusKind): ComposerIndicatorState = when (statusKind) {
    ChatStatusKind.Ready, ChatStatusKind.Stopped -> ComposerIndicatorState.Idle
    ChatStatusKind.Working -> ComposerIndicatorState.Working
    ChatStatusKind.Paused -> ComposerIndicatorState.Waiting
    ChatStatusKind.Unreachable -> ComposerIndicatorState.Error
}

/** Status-dock show/hide animation budget (attached above the editor). */
private const val STATUS_DOCK_ANIM_MS = 180

/** One queued steer prompt shown by [SteerMiniBar]. */
data class ComposerQueuedPrompt(
    val promptId: String,
    val text: String,
)

/**
 * Steer queue mini-bar for the composer's queued slot: collapsed to one
 * ≥48dp row (`»` + first prompt preview + `+N` + chevron), expanding to
 * the full [QueuedPromptChip] list with a per-chip remove ×. Remove only
 * drops the chip; it never edits the draft.
 */
@Composable
@Suppress("FunctionNaming")
fun SteerMiniBar(
    prompts: List<ComposerQueuedPrompt>,
    onDrop: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    if (prompts.isEmpty()) return
    var expanded by rememberSaveable { mutableStateOf(false) }
    val spacing = LocalAragentSpacingTokens.current
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(
                horizontal = spacing.sm,
                vertical = spacing.xs,
            ),
        verticalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        steerMiniBarHeader(
            prompts = prompts,
            expanded = expanded,
            onToggle = { expanded = !expanded },
        )
        if (expanded) {
            prompts.forEach { prompt ->
                QueuedPromptChip(
                    text = prompt.text,
                    onRemove = { onDrop(prompt.promptId) },
                )
            }
        }
    }
}

@Composable
private fun steerMiniBarHeader(
    prompts: List<ComposerQueuedPrompt>,
    expanded: Boolean,
    onToggle: () -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    val first = prompts.first()
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = dimens.touchTarget)
            .clip(MaterialTheme.shapes.small)
            .clickable(onClick = onToggle)
            .padding(horizontal = spacing.xs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        Text(
            text = "»",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.primary,
            softWrap = false,
        )
        Text(
            text = first.text,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (prompts.size > 1) {
            Text(
                text = "+${prompts.size - 1}",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                softWrap = false,
            )
        }
        Icon(
            imageVector = if (expanded) {
                AragentIcons.Outlined.ExpandLess
            } else {
                AragentIcons.Outlined.ExpandMore
            },
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(dimens.iconMd),
        )
    }
}

/** One queued prompt above the composer with a per-item remove ×. */
@Composable
private fun QueuedPromptChip(
    text: String,
    onRemove: (() -> Unit)?,
) {
    Surface(
        shape = MaterialTheme.shapes.small,
        color = MaterialTheme.colorScheme.surfaceContainer,
        contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.padding(
                start = LocalAragentSpacingTokens.current.md,
                end = if (onRemove != null) {
                    LocalAragentSpacingTokens.current.xs
                } else {
                    LocalAragentSpacingTokens.current.md
                },
            ),
        ) {
            Text(
                text = stringResource(R.string.queued_prompt_label, text),
                style = MaterialTheme.typography.bodySmall,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (onRemove != null) {
                IconButton(
                    onClick = onRemove,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                ) {
                    // 12dp remove glyph (design standard §6 slot-3 icon size).
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = stringResource(R.string.queued_prompt_remove),
                        modifier = Modifier.size(12.dp),
                    )
                }
            }
        }
    }
}

/**
 * Unified two-row composer window: the editor row ([ChatComposerCore])
 * above the status row ([ChatStatusBar]) inside one unframed surface
 * (owner instruction: no outer frame/border around the whole input
 * block; only the fill remains).
 *
 * The surface owns the fill and IME inset for both rows, and
 * animates the window height so inline growth (up to 280dp) and the
 * fullscreen toggle transition without replacing the text field.
 * [queuedRow] is the optional steer/queued-prompts slot above the editor.
 */
@Composable
@Suppress("FunctionNaming", "LongParameterList")
fun ComposerPanel(
    modifier: Modifier = Modifier,
    applyImePadding: Boolean = true,
    statusRow: @Composable () -> Unit,
    queuedRow: @Composable () -> Unit = {},
    queuedVisible: Boolean = false,
    editorRow: @Composable () -> Unit,
) {
    val reduceMotion = rememberReduceMotion()
    val dockDuration = if (reduceMotion) 0 else STATUS_DOCK_ANIM_MS
    Surface(
        modifier = modifier
            .fillMaxWidth()
            .navigationBarsPadding()
            .then(if (applyImePadding) Modifier.imePadding() else Modifier),
        shape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp),
        color = MaterialTheme.colorScheme.surfaceContainerLow,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .animateContentSize(
                    animationSpec = tween(
                        durationMillis = dockDuration,
                        easing = AragentMotion.emphDecel,
                    ),
                ),
        ) {
            AnimatedVisibility(
                visible = queuedVisible,
                enter = expandVertically(
                    animationSpec = tween(
                        durationMillis = dockDuration,
                        easing = AragentMotion.emphDecel,
                    ),
                    expandFrom = Alignment.Bottom,
                ) + fadeIn(
                    tween(
                        durationMillis = dockDuration,
                        easing = AragentMotion.emphDecel,
                    ),
                ),
                exit = shrinkVertically(
                    animationSpec = tween(
                        durationMillis = dockDuration,
                        easing = AragentMotion.emphAccel,
                    ),
                    shrinkTowards = Alignment.Bottom,
                ) + fadeOut(
                    tween(
                        durationMillis = dockDuration,
                        easing = AragentMotion.emphAccel,
                    ),
                ),
            ) {
                queuedRow()
            }
            editorRow()
            statusRow()
        }
    }
}

/**
 * Shared free-form thinking level dialog: localized labels, an
 * always-reachable clear action (blank submit also clears), input
 * normalized via [normalizeCustomThinkingLevel] so values the
 * engine would reject never reach the caller as valid submits.
 */
@Composable
@Suppress("FunctionNaming")
fun CustomThinkingDialog(
    initial: String,
    onDismiss: () -> Unit,
    onSubmit: (String?) -> Unit,
) {
    var value by remember { mutableStateOf(initial) }
    AlertDialog(
        onDismissRequest = onDismiss,
        confirmButton = {
            TextButton(
                onClick = { onSubmit(normalizeCustomThinkingLevel(value)) },
            ) {
                Text(text = stringResource(R.string.action_ok), style = MaterialTheme.typography.labelMedium)
            }
        },
        dismissButton = {
            Row {
                TextButton(onClick = { onSubmit(null) }) {
                    Text(
                        text = stringResource(R.string.thinking_custom_clear),
                        style = MaterialTheme.typography.labelMedium,
                    )
                }
                TextButton(onClick = onDismiss) {
                    Text(text = stringResource(R.string.action_cancel), style = MaterialTheme.typography.labelMedium)
                }
            }
        },
        text = {
            OutlinedTextField(
                value = value,
                onValueChange = { value = it },
                singleLine = true,
                label = { Text(text = stringResource(R.string.thinking_custom_label)) },
            )
        },
    )
}
