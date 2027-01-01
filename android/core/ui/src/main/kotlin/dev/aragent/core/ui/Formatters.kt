package dev.aragent.core.ui

import android.content.res.Resources
import androidx.compose.ui.graphics.Color
import java.util.Locale

/** Compact token counts shared by chat stats and session summaries. */
fun formatTokens(count: Long): String = when {
    count < 0 -> "0"
    count < 1_000 -> count.toString()
    count < 1_000_000 -> String.format(Locale.US, "%.1fk", count / 1_000.0)
    count < 1_000_000_000 -> String.format(Locale.US, "%.1fM", count / 1_000_000.0)
    else -> String.format(Locale.US, "%.1fB", count / 1_000_000_000.0)
}

/** Compact count for session/info surfaces: same scale as [formatTokens]
 *  (`52900` -> `52.9k`, counts under 1000 pass through unchanged). */
fun formatCompactCount(count: Long): String = formatTokens(count)

/** Display name for a provider-prefixed model id: the substring after the
 *  FIRST `/` (`openai/gpt-5` -> `gpt-5`, `a/b/c` -> `b/c`); ids without a
 *  prefix pass through unchanged. Display only — never feed back as an id. */
fun modelDisplayName(id: String): String {
    val trimmed = id.trim()
    val slash = trimmed.indexOf('/')
    return if (slash >= 0) trimmed.substring(slash + 1) else trimmed
}

/**
 * Dollar cost with enough precision for sub-cent turns. With
 * [withSymbol] = false the bare number is returned for call sites whose
 * string resource already carries the `$` prefix.
 */
fun formatCost(cost: Double, withSymbol: Boolean = true): String {
    val prefix = if (withSymbol) "$" else ""
    return when {
        !cost.isFinite() || cost <= 0.0 -> "${prefix}0.00"
        cost < 0.01 -> String.format(Locale.US, "$prefix%.4f", cost)
        cost < 1.0 -> String.format(Locale.US, "$prefix%.3f", cost)
        else -> String.format(Locale.US, "$prefix%.2f", cost)
    }
}

/** Duration in OMP `formatDuration` shape (packages/utils/src/format.ts:10-27):
 *  `123ms`, `1.5s` (1dp, trailing `.0` trimmed), `30m15s`/`30m`, `2h30m`, `3d2h`.
 *  Sub-second values localize (`141 мс` / `141ms`). */
fun formatDuration(
    millis: Long,
    russianLocale: Boolean = Locale.getDefault().language == "ru",
): String {
    if (millis <= 0) return if (russianLocale) "0 мс" else "0ms"
    val sec = 1_000L
    val min = 60 * sec
    val hour = 60 * min
    val day = 24 * hour
    return when {
        millis < sec -> if (russianLocale) "$millis мс" else "${millis}ms"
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

/** `<1%` for positive usage rounding to 0, else `N%`. */
fun formatContextPercent(contextPercent: Int, contextUsedTokens: Long): String =
    if (contextPercent == 0 && contextUsedTokens > 0L) {
        "<1%"
    } else {
        "${contextPercent.coerceAtLeast(0)}%"
    }

private const val PERCENT_TENTHS_SCALE = 1_000L
private const val PERCENT_TENTHS_PER_UNIT = 10L
private const val PERCENT_SUB_TEN_TENTHS = 100L
private const val PERCENT_MAX = 100L

/** Top-bar context label with one-decimal resolution below 10%: a 1M
 *  window moves only 0.1% per ~1k prompt tokens, so integer truncation
 *  would freeze the label at `<1%` across many turns. Falls back to
 *  [formatContextPercent] when no engine/catalog window is known. */
fun formatContextPercentPrecise(
    contextPercent: Int,
    contextUsedTokens: Long,
    windowTokens: Long?,
): String = when {
    windowTokens == null || windowTokens <= 0L ->
        formatContextPercent(contextPercent, contextUsedTokens)
    contextUsedTokens <= 0L -> "0%"
    else -> {
        val capped = contextUsedTokens.coerceAtMost(windowTokens)
        val tenths = (capped * PERCENT_TENTHS_SCALE + windowTokens / 2L) / windowTokens
        when {
            tenths <= 0L -> "<0.1%"
            tenths < PERCENT_SUB_TEN_TENTHS ->
                "${tenths / PERCENT_TENTHS_PER_UNIT}." +
                    "${tenths % PERCENT_TENTHS_PER_UNIT}%"
            // Integer percentages round from the raw ratio, never from the
            // already-rounded tenths value (10.46% must stay 10%, not 11%).
            else -> "${(capped * PERCENT_MAX + windowTokens / 2L) / windowTokens}%"
        }
    }
}

/** Backdrop scrim: black 72% on AMOLED, theme scrim 45% in light. */
fun popupBackdropScrim(background: Color, scrim: Color): Color =
    if (background == Color.Black) {
        Color.Black.copy(alpha = 0.72f)
    } else {
        scrim.copy(alpha = 0.45f)
    }

/** Percentage in `0..100`, clamped and rounded for meter labels. */
fun formatPercent(fraction: Double): String {
    val clamped = fraction.coerceIn(0.0, 1.0)
    return "${(clamped * 100).toInt()}%"
}

/**
 * Throughput as a bare `%.1f` number; callers append their unit
 * (`tok/s` inline, `/s` via the metrics string resources).
 */
fun formatRate(tokensPerSecond: Double): String =
    // Whole numbers drop the decimal (61.0 -> 61) so wide footer
    // values never clip at the right edge; fractions keep one digit.
    if (tokensPerSecond == tokensPerSecond.toLong().toDouble()) {
        tokensPerSecond.toLong().toString()
    } else {
        String.format(Locale.US, "%.1f", tokensPerSecond)
    }

// Patterns are compiled once; withLocale at call site keeps the current
// default locale (a runtime language switch must not leave stale month names).
private val chatTimeTodayFormatter =
    java.time.format.DateTimeFormatter.ofPattern("HH:mm:ss")

private val chatTimeOlderFormatter =
    java.time.format.DateTimeFormatter.ofPattern("dd MMM HH:mm:ss")

/** Local turn timestamp: today renders `HH:mm:ss`; older days render
 *  `dd MMM HH:mm:ss`. Null when absent or unparsable. */
fun formatChatTime(createdAt: Long?): String? {
    if (createdAt == null || createdAt <= 0L) return null
    return runCatching {
        val dateTime = java.time.Instant.ofEpochMilli(createdAt).atZone(java.time.ZoneId.systemDefault())
        val formatter = if (dateTime.toLocalDate() == java.time.LocalDate.now()) {
            chatTimeTodayFormatter
        } else {
            chatTimeOlderFormatter
        }
        formatter.withLocale(Locale.getDefault()).format(dateTime)
    }.getOrNull()
}

// Pattern compiled once; withLocale at call site keeps the current
// default locale (runtime language switch must not leave stale output),
// matching the former AgentChatScreen session helpers.
private val sessionTimeFormatter =
    java.time.format.DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm")

/** Session timestamp `yyyy-MM-dd HH:mm` in the default locale; falls
 *  back to the raw epoch millis on format failure (former behaviour). */
fun formatSessionTime(createdAt: Long?): String? {
    if (createdAt == null || createdAt <= 0L) return null
    return runCatching {
        sessionTimeFormatter
            .withLocale(Locale.getDefault())
            .format(java.time.Instant.ofEpochMilli(createdAt).atZone(java.time.ZoneId.systemDefault()))
    }.getOrDefault(createdAt.toString())
}

/** Binary byte size: `123 B`, else one decimal in KB/MB/GB (capped at GB),
 *  formatted in the default locale. Null when absent or negative. */
fun formatSessionSize(bytes: Long?): String? {
    if (bytes == null || bytes < 0L) return null
    val units = arrayOf("B", "KB", "MB", "GB")
    var value = bytes.toDouble()
    var unitIndex = 0
    while (value >= 1024.0 && unitIndex < units.lastIndex) {
        value /= 1024.0
        unitIndex++
    }
    if (unitIndex == 0) return "$bytes B"
    return String.format(Locale.getDefault(), "%.1f %s", value, units[unitIndex])
}

/** Relative-age unit picked for a timestamp; [OlderDays] means "try the
 *  absolute timestamp, else fall back to days". */
internal enum class RelativeAgeUnit { Now, Minutes, Hours, Days, Weeks, OlderDays }

/** Unit and quantity behind [formatRelativeAge]; [quantity] is passed to
 *  the unit's localized string resource (0 for [RelativeAgeUnit.Now]). */
internal data class RelativeAgeBucket(val unit: RelativeAgeUnit, val quantity: Long = 0L)

/** Pure unit/count selection behind [formatRelativeAge]. Null when
 *  [timestampMs] is absent or non-positive; future timestamps clamp to
 *  "now". */
internal fun relativeAgeBucket(timestampMs: Long?, nowMs: Long): RelativeAgeBucket? {
    if (timestampMs == null || timestampMs <= 0L) return null
    val diffMs = (nowMs - timestampMs).coerceAtLeast(0L)
    val minutes = diffMs / 60_000L
    val hours = minutes / 60L
    val days = hours / 24L
    val weeks = days / 7L
    return when {
        minutes < 1L -> RelativeAgeBucket(RelativeAgeUnit.Now)
        minutes < 60L -> RelativeAgeBucket(RelativeAgeUnit.Minutes, minutes)
        hours < 24L -> RelativeAgeBucket(RelativeAgeUnit.Hours, hours)
        days < 7L -> RelativeAgeBucket(RelativeAgeUnit.Days, days)
        weeks < 10L -> RelativeAgeBucket(RelativeAgeUnit.Weeks, weeks)
        else -> RelativeAgeBucket(RelativeAgeUnit.OlderDays, days)
    }
}

/** Compact relative age in the OMP resume-list style: now, 2 min, 1 h,
 *  5 d, 1 w; localized through [resources] and older falls back to
 *  [formatSessionTime]. */
fun formatRelativeAge(
    resources: Resources,
    timestampMs: Long?,
    nowMs: Long = System.currentTimeMillis(),
): String? {
    val bucket = relativeAgeBucket(timestampMs, nowMs) ?: return null
    return when (bucket.unit) {
        RelativeAgeUnit.Now -> resources.getString(R.string.relative_age_now)
        RelativeAgeUnit.Minutes -> resources.getString(R.string.relative_age_minutes, bucket.quantity)
        RelativeAgeUnit.Hours -> resources.getString(R.string.relative_age_hours, bucket.quantity)
        RelativeAgeUnit.Days -> resources.getString(R.string.relative_age_days, bucket.quantity)
        RelativeAgeUnit.Weeks -> resources.getString(R.string.relative_age_weeks, bucket.quantity)
        RelativeAgeUnit.OlderDays -> formatSessionTime(timestampMs)
            ?: resources.getString(R.string.relative_age_days, bucket.quantity)
    }
}
