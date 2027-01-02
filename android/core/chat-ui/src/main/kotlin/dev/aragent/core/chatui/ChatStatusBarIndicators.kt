package dev.aragent.core.chatui

import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.rememberReduceMotion

/** Mode-dependent tone for the permission pill: permissive `yolo`
 *  reads danger, `accept` cautions, `prompt` is the primary action,
 *  and `readonly`/unknown values stay neutral. */
internal fun permissionModeTone(mode: String): PermissionModeTone =
    when (permissionModeLabelKey(mode)) {
        "yolo" -> PermissionModeTone.Danger
        "accept" -> PermissionModeTone.Warning
        "prompt" -> PermissionModeTone.Primary
        else -> PermissionModeTone.Neutral
    }

/** Raw thinking-level text for the status-bar indicator: the wire
 *  value verbatim (trimmed), never the localized label. The dropdown
 *  rows keep [thinkingLevelLabel]; only this trigger is unlocalized. */
internal fun thinkingLevelDisplayText(level: String): String = level.trim()

/** Idle halo breathing bounds (slow alpha/scale pulse). */
private const val IDLE_HALO_BREATH_MS = 1800
private const val IDLE_HALO_MIN_ALPHA = 0.12f
private const val IDLE_HALO_MAX_ALPHA = 0.28f
private const val IDLE_HALO_MIN_SCALE = 0.92f
private const val IDLE_HALO_MAX_SCALE = 1.15f
private const val IDLE_HALO_STATIC_BREATH = 0.5f

/** Halo alpha for a normalized breath value in [0,1] (clamped). */
internal fun idleHaloAlpha(breath: Float): Float =
    IDLE_HALO_MIN_ALPHA +
        (IDLE_HALO_MAX_ALPHA - IDLE_HALO_MIN_ALPHA) * breath.coerceIn(0f, 1f)

/** Halo scale for a normalized breath value in [0,1] (clamped). */
internal fun idleHaloScale(breath: Float): Float =
    IDLE_HALO_MIN_SCALE +
        (IDLE_HALO_MAX_SCALE - IDLE_HALO_MIN_SCALE) * breath.coerceIn(0f, 1f)

/** Idle marker: a slow breathing halo around a steady core dot —
 *  expressive but calm, and fully static (mid-breath) when the
 *  system Reduce Motion flag is on. The working pulse keeps its own
 *  faster, stronger treatment. */
@Composable
@Suppress("FunctionNaming")
internal fun IdleStatusIndicator(description: String) {
    val reduceMotion = rememberReduceMotion()
    val breath = if (reduceMotion) {
        IDLE_HALO_STATIC_BREATH
    } else {
        val transition = rememberInfiniteTransition(label = "idleBreath")
        val animated by transition.animateFloat(
            initialValue = 0f,
            targetValue = 1f,
            animationSpec = infiniteRepeatable(
                animation = tween(durationMillis = IDLE_HALO_BREATH_MS),
                repeatMode = RepeatMode.Reverse,
            ),
            label = "idleHaloBreath",
        )
        animated
    }
    Box(
        modifier = Modifier
            .size(24.dp)
            .graphicsLayer {
                val haloScale = idleHaloScale(breath)
                scaleX = haloScale
                scaleY = haloScale
            }
            .background(
                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(
                    alpha = idleHaloAlpha(breath),
                ),
                shape = CircleShape,
            )
            .semantics { contentDescription = description },
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .size(11.dp)
                .background(
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    shape = CircleShape,
                ),
        )
    }
}
