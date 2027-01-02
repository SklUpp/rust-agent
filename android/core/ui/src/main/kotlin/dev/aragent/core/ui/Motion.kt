package dev.aragent.core.ui

import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.Easing
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.TweenSpec
import androidx.compose.animation.core.tween

private const val EMPH_DECEL_X1 = 0.05f
private const val EMPH_DECEL_Y1 = 0.7f
private const val EMPH_DECEL_X2 = 0.1f
private const val EMPH_ACCEL_X1 = 0.3f
private const val EMPH_ACCEL_Y1 = 0.0f
private const val EMPH_ACCEL_X2 = 0.8f
private const val EMPH_ACCEL_Y2 = 0.15f

/** Shared chat motion budget and M3 easing vocabulary. */
object AragentMotion {
    const val SHORT1_MS = 100
    const val SHORT2_MS = 150
    const val SHORT3_MS = 200
    const val MEDIUM1_MS = 250

    val emphDecel: Easing = CubicBezierEasing(
        EMPH_DECEL_X1,
        EMPH_DECEL_Y1,
        EMPH_DECEL_X2,
        1f,
    )
    val emphAccel: Easing = CubicBezierEasing(
        EMPH_ACCEL_X1,
        EMPH_ACCEL_Y1,
        EMPH_ACCEL_X2,
        EMPH_ACCEL_Y2,
    )
    val standard: Easing = FastOutSlowInEasing
}

/** Duration collapses to zero under system Reduce Motion. */
fun <T> motionTween(
    reduceMotion: Boolean,
    durationMillis: Int,
    easing: Easing = AragentMotion.standard,
): TweenSpec<T> = tween(
    durationMillis = if (reduceMotion) 0 else durationMillis,
    easing = easing,
)
