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

/** Elapsed milliseconds as `12s`, `4m 05s`, `1h 20m`. */
fun formatElapsed(millis: Long): String {
    if (millis <= 0) return "0s"
    val totalSeconds = millis / 1_000
    val hours = totalSeconds / 3_600
    val minutes = (totalSeconds % 3_600) / 60
    val seconds = totalSeconds % 60
    return when {
        hours > 0 -> String.format(Locale.US, "%dh %02dm", hours, minutes)
        minutes > 0 -> String.format(Locale.US, "%dm %02ds", minutes, seconds)
        else -> "${seconds}s"
    }
}

/** Percentage in `0..100`, clamped and rounded for meter labels. */
fun formatPercent(fraction: Double): String {
    val clamped = fraction.coerceIn(0.0, 1.0)
    return "${(clamped * 100).toInt()}%"
}
