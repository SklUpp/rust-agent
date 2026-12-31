package dev.aragent.core.chatui

import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material.icons.outlined.KeyboardArrowUp
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.TextButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.draw.clip
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.tnum
import dev.aragent.core.ui.modelDisplayName
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.systemFontWeightAdjustment

/** Status indicator shown instead of a status text label. */
enum class ChatStatusKind {
    Ready,
    Working,
    Paused,
    Stopped,
    Unreachable,
}

/** Four-state composer indicator derived from the chat status kind:
 *  idle (ready/stopped), working, waiting (approval/ask pending), error. */
enum class ComposerIndicatorState {
    Idle,
    Working,
    Waiting,
    Error,
}

/**
 * True when the rounded context percent is 0 but usage is actually above
 * zero (backend rounds the percent, so a small live context would read
 * `ctx 0%`): the chip then shows `<1%` instead of a misleading zero.
 * Unknown usage ([contextUsedTokens] null) keeps the plain percent.
 */
internal fun contextUsageUnderOnePercent(
    contextPercent: Int?,
    contextUsedTokens: Long?,
): Boolean = contextPercent == 0 && (contextUsedTokens ?: 0L) > 0L

/** Localized display label for a known thinking level; custom values
 *  render verbatim. */
@Composable
internal fun thinkingLevelLabel(level: String): String = when (thinkingLevelLabelKey(level)) {
    "none" -> stringResource(R.string.thinking_level_none)
    "minimal" -> stringResource(R.string.thinking_level_minimal)
    "low" -> stringResource(R.string.thinking_level_low)
    "medium" -> stringResource(R.string.thinking_level_medium)
    "high" -> stringResource(R.string.thinking_level_high)
    "xhigh" -> stringResource(R.string.thinking_level_xhigh)
    else -> level
}

/** Localized display label for a known permission mode; unknown wire
 *  values render verbatim. */
@Composable
internal fun permissionModeLabel(mode: String): String = when (permissionModeLabelKey(mode)) {
    "yolo" -> stringResource(R.string.permission_mode_yolo)
    "accept" -> stringResource(R.string.permission_mode_accept)
    "prompt" -> stringResource(R.string.permission_mode_prompt)
    "readonly" -> stringResource(R.string.permission_mode_readonly)
    else -> mode
}

/** One dropdown entry with the active item marked by a check and
 *  emphasis (shared by the thinking and permission menus). */
@Composable
@Suppress("FunctionNaming")
internal fun ChatMenuOptionRow(
    label: String,
    active: Boolean,
    onClick: () -> Unit,
) {
    DropdownMenuItem(
        text = {
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium.tnum,
                fontWeight = if (active) FontWeight.SemiBold else FontWeight.Normal,
                color = if (active) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
                maxLines = 1,
            )
        },
        trailingIcon = if (active) {
            {
                Icon(
                    imageVector = AragentIcons.Outlined.Check,
                    contentDescription = stringResource(R.string.active),
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconSmMd),
                )
            }
        } else {
            null
        },
        onClick = onClick,
    )
}

/** Minimum height of the one-line status bar. */
internal val ChatStatusBarMinHeight = 40.dp

/** Minimum height of the bar's tap areas (model chip, thinking
 *  level, and permission pill): a full-height target instead of the
 *  bare text height, which was hard to tap. */
internal val ChatStatusBarTouchMinHeight = 48.dp

/** Fixed width of the status-indicator slot: the indicator owns this
 *  space and never overlays the model chip text. */
internal val ChatStatusBarIndicatorSlotWidth = 24.dp

/** Working-state dot pulse half-period (alpha/scale breathe). */
private const val WORKING_PULSE_MS = 700
private const val WORKING_PULSE_MIN_ALPHA = 0.35f
private const val WORKING_PULSE_MAX_ALPHA = 1f
private const val WORKING_PULSE_MIN_SCALE = 0.85f
private const val WORKING_PULSE_SCALE_SPAN = 0.15f

/**
 * Composer bottom status row.
 *
 * One compact line: the four-state indicator (idle/working/waiting/
 * error), the model and thinking tap zones (each at least
 * [ChatStatusBarTouchMinHeight] tall), and the permission mode as a
 * single word. The row renders inside the unframed [ComposerPanel]
 * surface, which owns only the background fill.
 */
@Composable
@Suppress("FunctionNaming", "LongMethod", "LongParameterList")
fun ChatStatusBar(
    model: String,
    permissionMode: String = "yolo",
    thinkingLevel: String? = null,
    customThinkingLevel: String? = null,
    thinkingLevels: List<String> = emptyList(),
    onPermissionModeChange: ((String) -> Unit)? = null,
    onThinkingLevelChange: ((String) -> Unit)? = null,
    onModelClick: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
    statusKind: ChatStatusKind = ChatStatusKind.Ready,
) {
    val statusColors = LocalStatusColors.current
    val indicatorState = composerIndicatorState(statusKind)
    val statusDescription = stringResource(
        when (statusKind) {
            ChatStatusKind.Ready -> R.string.chat_status_ready
            ChatStatusKind.Working -> R.string.chat_status_working
            ChatStatusKind.Paused -> R.string.chat_status_paused
            ChatStatusKind.Stopped -> R.string.chat_status_stopped
            ChatStatusKind.Unreachable -> R.string.chat_status_unreachable
        },
    )
    val modelDescription = stringResource(R.string.chat_status_model_description, model)

    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = ChatStatusBarMinHeight)
            .padding(
                horizontal = LocalAragentSpacingTokens.current.lg,
                vertical = LocalAragentSpacingTokens.current.xs,
            ),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
    ) {
        // The indicator owns a fixed slot (never an overlay on the model
        // text); every state renders exactly one marker.
        Box(
            modifier = Modifier.size(
                width = ChatStatusBarIndicatorSlotWidth,
                height = LocalAragentDimensTokens.current.iconMd,
            ),
            contentAlignment = Alignment.Center,
        ) {
            when (indicatorState) {
                ComposerIndicatorState.Idle -> Box(
                    modifier = Modifier
                        .size(LocalAragentSpacingTokens.current.sm)
                        .background(
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            shape = CircleShape,
                        )
                        .semantics { contentDescription = statusDescription },
                )
                ComposerIndicatorState.Working -> {
                    val transition = rememberInfiniteTransition(label = "workingPulse")
                    val pulse by transition.animateFloat(
                        initialValue = WORKING_PULSE_MIN_ALPHA,
                        targetValue = WORKING_PULSE_MAX_ALPHA,
                        animationSpec = infiniteRepeatable(
                            animation = tween(durationMillis = WORKING_PULSE_MS),
                            repeatMode = RepeatMode.Reverse,
                        ),
                        label = "workingPulseAlpha",
                    )
                    Box(
                        modifier = Modifier
                            .size(LocalAragentSpacingTokens.current.sm)
                            .graphicsLayer {
                                alpha = pulse
                                scaleX = WORKING_PULSE_MIN_SCALE + WORKING_PULSE_SCALE_SPAN * pulse
                                scaleY = WORKING_PULSE_MIN_SCALE + WORKING_PULSE_SCALE_SPAN * pulse
                            }
                            .background(color = statusColors.warning, shape = CircleShape)
                            .semantics { contentDescription = statusDescription },
                    )
                }
                ComposerIndicatorState.Waiting -> Icon(
                    imageVector = AragentIcons.Outlined.Pause,
                    contentDescription = statusDescription,
                    tint = statusColors.warning,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                )
                ComposerIndicatorState.Error -> Icon(
                    imageVector = AragentIcons.Outlined.ErrorOutline,
                    contentDescription = statusDescription,
                    tint = MaterialTheme.colorScheme.error,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                )
            }
        }
        val resolvedThinkingLevel = resolveCurrentThinkingLevel(
            thinkingLevel,
            customThinkingLevel,
            thinkingLevels,
        )
        ModelThinkingBlock(
            model = model,
            modelDescription = modelDescription,
            onModelClick = onModelClick,
            resolvedThinkingLevel = resolvedThinkingLevel,
            thinkingLevels = thinkingLevels,
            onThinkingLevelChange = onThinkingLevelChange,
        )
        Box(modifier = Modifier.weight(1f))
        if (permissionMode.isNotBlank()) {
            PermissionModePill(
                permissionMode = permissionMode,
                onPermissionModeChange = onPermissionModeChange,
            )
        }
    }
}

/** Permission modes offered by the status-bar dropdown (wire names
 *  shared with the engine `PermissionMode` presets). */
val CHAT_PERMISSION_MODES: List<String> = listOf("yolo", "accept", "prompt", "readonly")

/**
 * Thinking level shown next to the model as a button-like trigger:
 * the current level plus a disclosure arrow; tapping opens a
 * dropdown listing the model's extracted levels plus a custom entry
 * forwarded verbatim to the router as `reasoning_effort`. Without a
 * callback the level renders as plain text without the arrow.
 */
@Composable
@Suppress("FunctionNaming", "LongMethod")
private fun ThinkingLevelSegment(
    level: String,
    thinkingLevels: List<String>,
    onThinkingLevelChange: ((String) -> Unit)?,
) {
    val labelStyle = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold)
    val labelColor = MaterialTheme.colorScheme.onSurface
    if (onThinkingLevelChange == null) {
        Text(
            text = thinkingLevelLabel(level),
            style = labelStyle,
            color = labelColor,
            maxLines = 1,
            softWrap = false,
            modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.sm),
        )
        return
    }
    var showThinkingMenu by remember { mutableStateOf(false) }
    var showCustom by remember { mutableStateOf(false) }
    Box {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
            modifier = Modifier
                .minimumInteractiveComponentSize()
                .heightIn(min = ChatStatusBarTouchMinHeight)
                .clickable { showThinkingMenu = true }
                .padding(horizontal = LocalAragentSpacingTokens.current.sm),
        ) {
            Text(
                text = thinkingLevelLabel(level),
                style = labelStyle,
                color = labelColor,
                maxLines = 1,
                softWrap = false,
            )
            Icon(
                imageVector = if (showThinkingMenu) {
                    Icons.Outlined.KeyboardArrowUp
                } else {
                    Icons.Outlined.KeyboardArrowDown
                },
                contentDescription = null,
                tint = labelColor,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
            )
        }
        DropdownMenu(expanded = showThinkingMenu, onDismissRequest = { showThinkingMenu = false }) {
            thinkingLevels.forEach { option ->
                ChatMenuOptionRow(
                    label = thinkingLevelLabel(option),
                    active = isDropdownOptionActive(option, level),
                    onClick = {
                        showThinkingMenu = false
                        onThinkingLevelChange(option)
                    },
                )
            }
            ChatMenuOptionRow(
                label = stringResource(R.string.thinking_custom_entry),
                active = level.isNotBlank() && level !in thinkingLevels,
                onClick = {
                    showThinkingMenu = false
                    showCustom = true
                },
            )
        }
    }
    if (showCustom) {
        CustomThinkingDialog(
            initial = level,
            onDismiss = { showCustom = false },
            onSubmit = { value ->
                showCustom = false
                onThinkingLevelChange(value.orEmpty())
            },
        )
    }
}

/**
 * Right-side permission-mode trigger: the action-permission mechanism
 * as a plain text button with a disclosure arrow, visually separate
 * from the thinking level next to the model. With
 * [onPermissionModeChange] it opens the [CHAT_PERMISSION_MODES]
 * dropdown; without a callback it renders as plain text.
 */
@Composable
@Suppress("FunctionNaming")
private fun ModelThinkingBlock(
    model: String,
    modelDescription: String,
    onModelClick: (() -> Unit)?,
    resolvedThinkingLevel: String?,
    thinkingLevels: List<String>,
    onThinkingLevelChange: (String) -> Unit,
) {
    val fontWeightAdjustment = systemFontWeightAdjustment()
    val showThinking = resolvedThinkingLevel != null && thinkingLevels.isNotEmpty()
    if (model.isNotBlank() || showThinking) {
        Row(
            modifier = Modifier
                .clip(MaterialTheme.shapes.small)
                .background(
                    MaterialTheme.colorScheme.surfaceContainerLow,
                    MaterialTheme.shapes.small,
                )
                .border(1.dp, MaterialTheme.colorScheme.outlineVariant, MaterialTheme.shapes.small),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (model.isNotBlank()) {
                Box(
                    modifier = Modifier
                        .minimumInteractiveComponentSize()
                        .heightIn(min = ChatStatusBarTouchMinHeight)
                        .clickable(enabled = onModelClick != null) { onModelClick?.invoke() }
                        .padding(
                            horizontal = LocalAragentSpacingTokens.current.md,
                            vertical = LocalAragentSpacingTokens.current.sm,
                        )
                        .semantics { contentDescription = modelDescription },
                    contentAlignment = Alignment.Center,
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(
                            LocalAragentSpacingTokens.current.xxs,
                        ),
                    ) {
                        Text(
                            text = modelDisplayName(model),
                            style = MaterialTheme.typography.labelMedium,
                            fontWeight = normalizedFontWeight(
                                FontWeight.SemiBold,
                                fontWeightAdjustment,
                            ),
                            color = MaterialTheme.colorScheme.onSurface,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.widthIn(max = 200.dp),
                        )
                        if (onModelClick != null) {
                            Icon(
                                imageVector = Icons.Outlined.KeyboardArrowDown,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.onSurface,
                                modifier = Modifier.size(
                                    LocalAragentDimensTokens.current.iconSm,
                                ),
                            )
                        }
                    }
                }
            }
            if (showThinking) {
                ThinkingLevelSegment(
                    level = resolvedThinkingLevel.orEmpty(),
                    thinkingLevels = thinkingLevels,
                    onThinkingLevelChange = onThinkingLevelChange,
                )
            }
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun PermissionModePill(
    permissionMode: String,
    onPermissionModeChange: ((String) -> Unit)?,
) {
    var showPermissionMenu by remember { mutableStateOf(false) }
    val labelStyle = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold)
    Box {
        Row(
            modifier = Modifier
                .minimumInteractiveComponentSize()
                .heightIn(min = ChatStatusBarTouchMinHeight)
                // Same minimal pill as the model block.
                .clip(MaterialTheme.shapes.small)
                .background(
                    MaterialTheme.colorScheme.surfaceContainerLow,
                    MaterialTheme.shapes.small,
                )
                .border(1.dp, MaterialTheme.colorScheme.outlineVariant, MaterialTheme.shapes.small)
                .then(
                    if (onPermissionModeChange != null) {
                        Modifier.clickable { showPermissionMenu = true }
                    } else {
                        Modifier
                    },
                )
                .padding(horizontal = LocalAragentSpacingTokens.current.sm),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
        ) {
            Text(
                text = permissionModeShortLabel(permissionMode),
                style = labelStyle,
                color = MaterialTheme.colorScheme.onSurface,
                maxLines = 1,
                softWrap = false,
            )
            if (onPermissionModeChange != null) {
                Icon(
                    imageVector = if (showPermissionMenu) {
                        Icons.Outlined.KeyboardArrowUp
                    } else {
                        Icons.Outlined.KeyboardArrowDown
                    },
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                )
            }
        }
        if (onPermissionModeChange != null) {
            PermissionModeDropdown(
                expanded = showPermissionMenu,
                permissionMode = permissionMode,
                onDismiss = { showPermissionMenu = false },
                onSelect = { mode ->
                    showPermissionMenu = false
                    onPermissionModeChange(mode)
                },
            )
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun PermissionModeDropdown(
    expanded: Boolean,
    permissionMode: String,
    onDismiss: () -> Unit,
    onSelect: (String) -> Unit,
) {
    DropdownMenu(expanded = expanded, onDismissRequest = onDismiss) {
        CHAT_PERMISSION_MODES.forEach { mode ->
            ChatMenuOptionRow(
                label = permissionModeLabel(mode),
                active = isDropdownOptionActive(mode, permissionMode, ignoreCase = true),
                onClick = { onSelect(mode) },
            )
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
