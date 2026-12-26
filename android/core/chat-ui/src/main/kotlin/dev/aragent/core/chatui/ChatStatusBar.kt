package dev.aragent.core.chatui

import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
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
import dev.aragent.core.ui.modelDisplayName
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.systemFontWeightAdjustment
import kotlin.math.PI
import kotlin.math.sin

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

/**
 * One-line under-composer status bar.
 *
 * One compact line: status wave-dot indicator (a wave while Working that
 * collapses to a single dimmed dot when Ready; Paused/Stopped/Unreachable
 * keep their distinct icons), clickable model, workspace (or session
 * fallback), context percentage when the backend exposes a context
 * window (hidden while unknown). No activity text segment: the live
 * turn state is shown by the timeline's live row instead.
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
    val separatorColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60)
    val fontWeightAdjustment = systemFontWeightAdjustment()

    val working = statusKind == ChatStatusKind.Working

    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.xxs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
    ) {
        if (working || statusKind == ChatStatusKind.Ready) {
            StatusWaveDotIndicator(
                working = working,
                // Working state carries the warning status color; the
                // settled Ready dot stays neutral.
                color = if (working) statusTint else MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.semantics { contentDescription = statusDescription },
            )
        } else {
            Icon(
                imageVector = statusIcon,
                contentDescription = statusDescription,
                tint = statusTint,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
            )
        }
        if (model.isNotBlank()) {
            Box(
                modifier = Modifier
                    // No 48dp touch floor: minimumInteractiveComponentSize
                    // is a layout modifier and would grow this dense bar
                    // to 52dp (registered deviation, design-patterns §13).
                    .clickable(enabled = onModelClick != null) { onModelClick?.invoke() }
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
            StatusSeparator(color = separatorColor)
        }
        Box(
                modifier = Modifier
                    // No 48dp touch floor here either (§13 deviation).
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
            StatusSeparator(color = separatorColor)
            Text(
                text = if (contextUsageUnderOnePercent(contextPercent, contextUsedTokens)) {
                    stringResource(R.string.chat_status_context_under_one_percent)
                } else {
                    stringResource(R.string.chat_status_context, contextPercent.coerceAtLeast(0))
                },
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        trailing()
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

/**
 * Monochrome wave-to-dot indicator for the Working/Ready states.
 *
 * Collapse 0 spreads three dots along a sine wave driven by the phase
 * (radians); 1 merges them into the single centered dot, dimmed to
 * alpha 0.45. Side dots fade out and travel to the center as collapse
 * grows; every dot eases its wave offset and a subtle scale pulse with
 * the same spread factor, so the idle dot sits still at rest. Dots are
 * drawn on a [Canvas] from [statusWaveDots] so the animation reads in
 * the draw phase only.
 *
 * Geometry: dotSize and step both come from the spacing `sm` token
 * (8.dp) — a narrow 24.dp-wide cluster; amplitude is a 2.5.dp literal
 * because no token carries that value (`xxs` is 2.dp). The fixed
 * container (dotSize + 2*step wide, dotSize + 2*amplitude = 13.dp tall)
 * keeps the bar's layout stable across the collapse. Mid-collapse the
 * center dot lifts by `2*amplitude*sin(pi*collapse)`, so the three dots
 * pass through a triangle formation (apex up) before merging into the
 * single centered circle; expansion reverses the same path.
 */
@Composable
private fun StatusWaveDotIndicator(
    working: Boolean,
    color: androidx.compose.ui.graphics.Color,
    modifier: Modifier = Modifier,
) {
    val dotSize = LocalAragentSpacingTokens.current.sm
    val step = LocalAragentSpacingTokens.current.sm
    val amplitude = 2.5.dp
    // Animations live inside the indicator and are read only in the
    // Canvas draw scope below, so the wave neither recomposes this
    // composable nor the surrounding status bar while generating.
    val collapse by animateFloatAsState(
        targetValue = if (working) 0f else 1f,
        animationSpec = tween(durationMillis = 450, easing = FastOutSlowInEasing),
        label = "status-wave-collapse",
    )
    val phaseState = if (working) {
        val waveTransition = rememberInfiniteTransition(label = "status-wave-phase")
        waveTransition.animateFloat(
            initialValue = 0f,
            targetValue = (2 * PI).toFloat(),
            animationSpec = infiniteRepeatable(
                animation = tween(durationMillis = 1650, easing = LinearEasing),
                repeatMode = RepeatMode.Restart,
            ),
            label = "status-wave-phase",
        )
    } else {
        remember { mutableFloatStateOf(0f) }
    }
    Canvas(modifier = modifier.size(width = dotSize + step * 2, height = dotSize + amplitude * 2)) {
        val dotPx = dotSize.toPx()
        val stepPx = step.toPx()
        val amplitudePx = amplitude.toPx()
        statusWaveDots(collapse = collapse, phase = phaseState.value).forEach { dot ->
            drawCircle(
                color = color.copy(alpha = dot.alpha),
                radius = (dotPx / 2f) * dot.scale,
                center = center + Offset(x = stepPx * dot.xSteps, y = amplitudePx * dot.yAmplitude),
            )
        }
    }
}

/** One wave dot in step/amplitude units: horizontal offset in steps,
 *  vertical offset in amplitudes, plus alpha and scale pulse. */
internal data class StatusWaveDot(
    val xSteps: Float,
    val yAmplitude: Float,
    val alpha: Float,
    val scale: Float,
)

/** Pure wave geometry for [StatusWaveDotIndicator]: collapse 0 spreads
 *  three dots along a sine wave driven by [phase] (radians); 1 merges
 *  them into the single centered dot, dimmed to alpha 0.45 via the
 *  center dot's `1 - 0.55 * collapse`. Mid-collapse the center dot
 *  lifts by `2*sin(pi*collapse)` amplitudes (triangle apex). */
internal fun statusWaveDots(collapse: Float, phase: Float): List<StatusWaveDot> {
    val clampedCollapse = collapse.coerceIn(0f, 1f)
    val spread = 1f - clampedCollapse
    val triangle = sin(PI.toFloat() * clampedCollapse)
    val quarterTurn = PI.toFloat() / 2f
    return (-1..1).map { index ->
        val wave = sin(phase + index * quarterTurn)
        StatusWaveDot(
            xSteps = index * spread,
            yAmplitude = wave * spread - (if (index == 0) 2f * triangle else 0f),
            alpha = if (index == 0) 1f - 0.55f * clampedCollapse else spread,
            scale = 1f + 0.18f * wave * spread,
        )
    }
}
