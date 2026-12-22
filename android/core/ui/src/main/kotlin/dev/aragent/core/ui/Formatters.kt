package dev.aragent.core.ui

import java.util.Locale

/** Compact token counts shared by chat stats and session summaries. */
fun formatTokens(count: Long): String = when {
    count < 0 -> "0"
    count < 1_000 -> count.toString()
    count < 1_000_000 -> String.format(Locale.US, "%.1fk", count / 1_000.0)
    count < 1_000_000_000 -> String.format(Locale.US, "%.1fM", count / 1_000_000.0)
    else -> String.format(Locale.US, "%.1fB", count / 1_000_000_000.0)
}

/** Dollar cost with enough precision for sub-cent turns. */
fun formatCost(cost: Double): String = when {
    !cost.isFinite() || cost <= 0.0 -> "$0.00"
    cost < 0.01 -> String.format(Locale.US, "$%.4f", cost)
    cost < 1.0 -> String.format(Locale.US, "$%.3f", cost)
    else -> String.format(Locale.US, "$%.2f", cost)
}

/** Duration in OMP `formatDuration` shape (packages/utils/src/format.ts:10-27):
 *  `123ms`, `1.5s` (1dp, trailing `.0` trimmed), `30m15s`/`30m`, `2h30m`, `3d2h`. */
fun formatDuration(millis: Long): String {
    if (millis <= 0) return "0ms"
    val sec = 1_000L
    val min = 60 * sec
    val hour = 60 * min
    val day = 24 * hour
    return when {
        millis < sec -> "${millis}ms"
        millis < min -> String.format(Locale.US, "%.1f", millis / 1_000.0).removeSuffix(".0") + "s"
        millis < hour -> {
            val mins = millis / min
            val secs = (millis % min) / sec
            if (secs > 0) "${mins}m${secs}s" else "${mins}m"
        }
        millis < day -> {
            val hours = millis / hour
            val mins = (millis % hour) / min
            if (mins > 0) "${hours}h${mins}m" else "${hours}h"
        }
        else -> {
            val days = millis / day
            val hours = (millis % day) / hour
            if (hours > 0) "${days}d${hours}h" else "${days}d"
        }
    }
}

/** Elapsed milliseconds; delegates to [formatDuration] so tool headers and
 *  turn footers share one scale (was `12s`/`4m 05s`/`1h 20m`). */
fun formatElapsed(millis: Long): String = formatDuration(millis)

/** Percentage in `0..100`, clamped and rounded for meter labels. */
fun formatPercent(fraction: Double): String {
    val clamped = fraction.coerceIn(0.0, 1.0)
    return "${(clamped * 100).toInt()}%"
}
