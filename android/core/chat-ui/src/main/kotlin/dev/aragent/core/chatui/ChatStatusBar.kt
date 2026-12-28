package dev.aragent.core.chatui

import androidx.compose.foundation.background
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
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.MetaDivider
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

/** Minimum height of the one-line status bar: the 36 dp touch height
 *  plus the row's 2 dp top/bottom padding. Deliberately below the
 *  48 dp `touchTarget` token (registered dense-bar deviation, §13)
 *  so the bar stays compact under the composer. */
internal val ChatStatusBarMinHeight = 40.dp

/** Minimum height of the bar's tap areas (model chip and session
 *  info): a full-height target inside [ChatStatusBarMinHeight]
 *  instead of the bare text height, which was hard to tap. */
internal val ChatStatusBarTouchMinHeight = 36.dp

/** Fixed width of the status-indicator slot: the indicator owns this
 *  space and never overlays the model chip text. */
internal val ChatStatusBarIndicatorSlotWidth = 24.dp

/** Context-usage threshold where the status-bar percent turns warning. */
internal const val CHAT_STATUS_CONTEXT_WARNING_PERCENT = 65

/** Context-usage threshold where the status-bar percent turns error. */
internal const val CHAT_STATUS_CONTEXT_ERROR_PERCENT = 85

/**
 * One-line under-composer status bar.
 *
 * One compact line: status indicator (a standard Material 3
 * [CircularProgressIndicator] while Working; a single static dimmed dot
 * when Ready; Paused/Stopped/Unreachable keep their distinct icons),
 * clickable model, workspace (or session fallback), context percentage
 * when the backend exposes a context window (hidden while unknown). No
 * activity text segment: the live turn state is shown by the timeline's
 * live row instead.
 *
 * The bar is at least [ChatStatusBarMinHeight] tall and its tap
 * areas at least [ChatStatusBarTouchMinHeight] tall. Legacy
 * `status`/`active`/token parameters remain for source
 * compatibility; the compact bar renders icons and context percent
 * instead of token totals.
 */
@Composable
fun ChatStatusBar(
    status: String,
    active: Boolean,
    model: String,
    session: String,
    tokensIn: Long? = null,
    tokensOut: Long? = null,
    cacheRead: Long? = null,
    cacheWrite: Long? = null,
    onModelClick: (() -> Unit)? = null,
    onSessionInfoClick: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
    trailing: @Composable () -> Unit = {},
    statusKind: ChatStatusKind = if (active) ChatStatusKind.Working else ChatStatusKind.Ready,
    workspace: String = "",
    contextPercent: Int? = null,
    contextUsedTokens: Long? = null,
) {
    val statusColors = LocalStatusColors.current
    val statusIcon = when (statusKind) {
        ChatStatusKind.Ready -> Icons.Outlined.CheckCircle
        ChatStatusKind.Working -> Icons.Outlined.PlayArrow
        ChatStatusKind.Paused -> AragentIcons.Outlined.Pause
        ChatStatusKind.Stopped -> AragentIcons.Outlined.Stop
        ChatStatusKind.Unreachable -> AragentIcons.Outlined.ErrorOutline
    }
    val statusTint = when (statusKind) {
        ChatStatusKind.Ready -> statusColors.success
        ChatStatusKind.Working -> statusColors.warning
        ChatStatusKind.Paused -> statusColors.warning
        ChatStatusKind.Stopped -> MaterialTheme.colorScheme.onSurfaceVariant
        ChatStatusKind.Unreachable -> MaterialTheme.colorScheme.error
    }
    val statusDescription = stringResource(
        when (statusKind) {
            ChatStatusKind.Ready -> R.string.chat_status_ready
            ChatStatusKind.Working -> R.string.chat_status_working
            ChatStatusKind.Paused -> R.string.chat_status_paused
            ChatStatusKind.Stopped -> R.string.chat_status_stopped
            ChatStatusKind.Unreachable -> R.string.chat_status_unreachable
        },
    )
    val workspaceShort = workspace.trim().substringAfterLast('/').ifBlank { workspace.trim() }
    val topLabel = workspaceShort.ifBlank {
        session.trim().ifBlank { stringResource(R.string.chat_status_no_session) }
    }
    val modelDescription = stringResource(R.string.chat_status_model_description, model)
    val sessionInfoDescription = stringResource(R.string.chat_status_session_info_description, topLabel)
    val fontWeightAdjustment = systemFontWeightAdjustment()

    val working = statusKind == ChatStatusKind.Working

    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = ChatStatusBarMinHeight)
            .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.xxs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
    ) {
        // Status indicator owns a fixed slot (never an overlay on the
        // model text); the Row's spacedBy separates slot and model.
        Box(
            modifier = Modifier.size(
                width = ChatStatusBarIndicatorSlotWidth,
                height = LocalAragentDimensTokens.current.iconMd,
            ),
            contentAlignment = Alignment.Center,
        ) {
            when {
                working -> CircularProgressIndicator(
                    modifier = Modifier
                        .size(LocalAragentDimensTokens.current.iconSmMd)
                        .semantics { contentDescription = statusDescription },
                    strokeWidth = 2.dp,
                    color = statusTint,
                )
                statusKind == ChatStatusKind.Ready -> Box(
                    modifier = Modifier
                        .size(LocalAragentSpacingTokens.current.sm)
                        .background(
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                                .copy(alpha = AragentAlpha.alpha45),
                            shape = CircleShape,
                        )
                        .semantics { contentDescription = statusDescription },
                )
                else -> Icon(
                    imageVector = statusIcon,
                    contentDescription = statusDescription,
                    tint = statusTint,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                )
            }
        }
        if (model.isNotBlank()) {
            Box(
                modifier = Modifier
                    // Full-height chip: heightIn before clickable so the
                    // tap/ripple bounds cover the min height and the chip
                    // padding below. Still below the 48 dp touch floor
                    // (§13 dense-bar deviation); the padding-inclusive
                    // bounds are the easily tapped part of the bar.
                    .heightIn(min = ChatStatusBarTouchMinHeight)
                    .clickable(enabled = onModelClick != null) { onModelClick?.invoke() }
                    .padding(
                        horizontal = LocalAragentSpacingTokens.current.md,
                        vertical = LocalAragentSpacingTokens.current.sm,
                    )
                    .semantics { contentDescription = modelDescription },
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = modelDisplayName(model),
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment),
                    color = MaterialTheme.colorScheme.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.widthIn(max = 200.dp),
                )
            }
            MetaDivider()
        }
        Box(
                modifier = Modifier
                    // Same full-height tap area as the model chip (§13
                    // deviation applies here too).
                    .heightIn(min = ChatStatusBarTouchMinHeight)
                    .clickable(enabled = onSessionInfoClick != null) { onSessionInfoClick?.invoke() }
                .semantics {
                    if (onSessionInfoClick != null) {
                        contentDescription = sessionInfoDescription
                    }
                }
                .weight(1f),
            contentAlignment = Alignment.CenterStart,
        ) {
            Text(
                text = topLabel,
                style = MaterialTheme.typography.labelMedium,
                fontWeight = normalizedFontWeight(FontWeight.SemiBold, fontWeightAdjustment),
                color = MaterialTheme.colorScheme.onSurface,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (contextPercent != null) {
            MetaDivider()
            val contextColor = when {
                contextPercent >= CHAT_STATUS_CONTEXT_ERROR_PERCENT -> statusColors.error
                contextPercent >= CHAT_STATUS_CONTEXT_WARNING_PERCENT -> statusColors.warning
                else -> MaterialTheme.colorScheme.onSurfaceVariant
            }
            Text(
                text = if (contextUsageUnderOnePercent(contextPercent, contextUsedTokens)) {
                    stringResource(R.string.chat_status_context_under_one_percent)
                } else {
                    stringResource(R.string.chat_status_context, contextPercent.coerceAtLeast(0))
                },
                style = MaterialTheme.typography.labelSmall.tnum,
                color = contextColor,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        trailing()
    }
}
