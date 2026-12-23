package dev.aragent.core.chatui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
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
import dev.aragent.core.ui.StatusTone

/** Three-state indicator shown instead of a status text label. */
enum class ChatStatusKind {
    Ready,
    Working,
    Paused,
}

/** Current-activity label/detail fed into [ChatStatusBar] (thinking,
 *  streaming, running tool, cancelling); the standalone activity bar
 *  that used to render it had no callers and was removed. */
data class ChatActivity(
    val label: String,
    val detail: String? = null,
    val active: Boolean = true,
    val tone: StatusTone = StatusTone.Info,
)

/**
 * Two-line under-composer status bar.
 *
 * Line 1: status icon, current folder/repo (or session fallback), vertical
 * separator, context percentage (or placeholder when the backend does not
 * expose a context window yet).
 * Line 2: clickable model pill, vertical separator, short session label,
 * trailing slot.
 *
 * Legacy `status`/`active`/token parameters remain for source compatibility;
 * the compact bar renders icons and context percent instead of token totals.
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
    modifier: Modifier = Modifier,
    trailing: @Composable () -> Unit = {},
    statusKind: ChatStatusKind = if (active) ChatStatusKind.Working else ChatStatusKind.Ready,
    workspace: String = "",
    contextPercent: Int? = null,
    activityLabel: String? = null,
    activityDetail: String? = null,
) {
    val statusColors = LocalStatusColors.current
    val statusIcon = when (statusKind) {
        ChatStatusKind.Ready -> Icons.Outlined.CheckCircle
        ChatStatusKind.Working -> Icons.Outlined.PlayArrow
        ChatStatusKind.Paused -> AragentIcons.Outlined.Pause
    }
    val statusTint = when (statusKind) {
        ChatStatusKind.Ready -> statusColors.success
        ChatStatusKind.Working -> MaterialTheme.colorScheme.primary
        ChatStatusKind.Paused -> statusColors.warning
    }
    val statusDescription = stringResource(
        when (statusKind) {
            ChatStatusKind.Ready -> R.string.chat_status_ready
            ChatStatusKind.Working -> R.string.chat_status_working
            ChatStatusKind.Paused -> R.string.chat_status_paused
        },
    )
    val contextLabel = contextPercent?.let {
        stringResource(R.string.chat_status_context, it.coerceAtLeast(0))
    } ?: stringResource(R.string.chat_status_context_unknown)
    val activityText = listOfNotNull(activityLabel, activityDetail)
        .filter { it.isNotBlank() }
        .joinToString(" · ")
        .takeIf { it.isNotBlank() }
    val topLabel = workspace.trim().ifBlank {
        session.trim().ifBlank { stringResource(R.string.chat_status_no_session) }
    }
    val showSessionOnSecondLine = workspace.isNotBlank() && session.isNotBlank()
    val modelDescription = stringResource(R.string.chat_status_model_description, model)
    val separatorColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60)

    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.xs),
        verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
        ) {
            if (statusKind == ChatStatusKind.Working) {
                CircularProgressIndicator(
                    modifier = Modifier.size(LocalAragentSpacingTokens.current.lg),
                    color = statusTint,
                    strokeWidth = 2.dp,
                )
            } else {
                Icon(
                    imageVector = statusIcon,
                    contentDescription = statusDescription,
                    tint = statusTint,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                )
            }
            Text(
                text = topLabel,
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.SemiBold,
                color = MaterialTheme.colorScheme.onSurface,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (activityText != null) {
                StatusSeparator(color = separatorColor)
                Text(
                    text = activityText,
                    style = MaterialTheme.typography.labelSmall,
                    color = statusTint,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.widthIn(max = 150.dp),
                )
            }
            StatusSeparator(color = separatorColor)
            Text(
                text = contextLabel,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
            )
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
        ) {
            if (model.isNotBlank()) {
                Box(
                    modifier = Modifier
                        .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
                        .clickable(enabled = onModelClick != null) { onModelClick?.invoke() }
                        .semantics { contentDescription = modelDescription },
                    contentAlignment = Alignment.Center,
                ) {
                    Surface(
                        color = MaterialTheme.colorScheme.surfaceContainerHigh,
                        contentColor = MaterialTheme.colorScheme.onSurface,
                        shape = RoundedCornerShape(50),
                    ) {
                        Text(
                            text = model,
                            style = MaterialTheme.typography.labelSmall,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier
                                .widthIn(max = 200.dp)
                                .padding(horizontal = 10.dp, vertical = LocalAragentSpacingTokens.current.xs),
                        )
                    }
                }
            }
            if (model.isNotBlank() && showSessionOnSecondLine) {
                StatusSeparator(color = separatorColor)
            }
            if (showSessionOnSecondLine) {
                Text(
                    text = session,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
            } else {
                Spacer(modifier = Modifier.weight(1f))
            }
            trailing()
        }
    }
}

@Composable
private fun StatusSeparator(color: androidx.compose.ui.graphics.Color) {
    Text(
        text = "|",
        style = MaterialTheme.typography.labelSmall,
        color = color,
        maxLines = 1,
    )
}
