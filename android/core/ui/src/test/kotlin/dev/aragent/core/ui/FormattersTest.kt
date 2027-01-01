package dev.aragent.core.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Test

class FormattersTest {

    @Test
    fun formatContextPercentNeverShowsRawZeroForPositiveUsage() {
        // Wave 2: one shared label; positive usage rounding to 0 -> <1%.
        assertEquals("<1%", formatContextPercent(contextPercent = 0, contextUsedTokens = 1L))
        assertEquals("<1%", formatContextPercent(contextPercent = 0, contextUsedTokens = 9_000L))
        assertEquals("0%", formatContextPercent(contextPercent = 0, contextUsedTokens = 0L))
        assertEquals("42%", formatContextPercent(contextPercent = 42, contextUsedTokens = 12_345L))
        assertEquals("42%", formatContextPercent(contextPercent = 42, contextUsedTokens = 0L))
        assertEquals("0%", formatContextPercent(contextPercent = -3, contextUsedTokens = 0L))
        assertEquals("7%", formatContextPercent(contextPercent = 7, contextUsedTokens = 5L))
    }
    @Test
    fun preciseContextPercentKeepsSubOnePercentChangesVisible() {
        assertEquals("0.3%", formatContextPercentPrecise(0, 2_991L, 1_000_000L))
        assertEquals("0.7%", formatContextPercentPrecise(0, 6_761L, 1_000_000L))
        assertEquals("1.1%", formatContextPercentPrecise(1, 10_554L, 1_000_000L))
        assertEquals("<0.1%", formatContextPercentPrecise(0, 4L, 1_000_000L))
        assertEquals("0%", formatContextPercentPrecise(0, 0L, 1_000_000L))
        assertEquals("10%", formatContextPercentPrecise(10, 100_000L, 1_000_000L))
        // 10.46% rounds to 10%, not 11% through double rounding.
        assertEquals("10%", formatContextPercentPrecise(10, 104_600L, 1_000_000L))
        assertEquals("42%", formatContextPercentPrecise(42, 84_000L, 200_000L))
        assertEquals("<1%", formatContextPercentPrecise(0, 2_991L, null))
        assertEquals("<1%", formatContextPercentPrecise(0, 2_991L, 0L))
    }

    @Test
    fun popupBackdropScrimDarkensAmoledCanvasHarderThanLight() {
        val amoled = popupBackdropScrim(
            background = Color.Black,
            scrim = Color(0xFF201A17),
        )
        assertEquals(Color.Black, amoled.copy(alpha = 1f))
        assertEquals(0.72f, amoled.alpha, 0.01f)
        val light = popupBackdropScrim(
            background = Color(0xFFFFF8F0),
            scrim = Color(0xFF201A17),
        )
        assertEquals(0.45f, light.alpha, 0.01f)
    }
    @Test
    fun formatDurationLocalizesSubSecondValues() {
        assertEquals("141 мс", formatDuration(141, russianLocale = true))
        assertEquals("141ms", formatDuration(141, russianLocale = false))
        assertEquals("0 мс", formatDuration(0, russianLocale = true))
        assertEquals("1.5s", formatDuration(1500, russianLocale = true))
        assertEquals("1m30s", formatDuration(90_000, russianLocale = false))
    }
    @Test
    fun tableColumnWidthsAdaptToLongestCellWithClamps() {
        // Wave 3: widths follow content (8dp/char, 72..240dp clamp) so
        // date/number cells keep one unwrapped line.
        val table = MarkdownBlock.Table(
            header = listOf("Date", "Value"),
            rows = listOf(listOf("2026-12-31", "1,234,567"), listOf("x", "y")),
        )
        assertEquals(listOf(80.dp, 72.dp), tableColumnWidths(table))
        val wide = MarkdownBlock.Table(
            header = listOf("h"),
            rows = listOf(listOf("x".repeat(100))),
        )
        assertEquals(listOf(240.dp), tableColumnWidths(wide))
        val narrow = MarkdownBlock.Table(header = listOf("a"), rows = emptyList())
        assertEquals(listOf(72.dp), tableColumnWidths(narrow))
    }

    @Test
    fun formatCompactCountUsesTokenScale() {
        assertEquals("0", formatCompactCount(0))
        assertEquals("999", formatCompactCount(999))
        assertEquals("52.9k", formatCompactCount(52_900))
        assertEquals("1.5M", formatCompactCount(1_500_000))
        assertEquals("0", formatCompactCount(-5))
    }
    @Test
    fun formatSessionSizeUsesBinaryUnitsAndBounds() {
        assertEquals("0 B", formatSessionSize(0))
        assertEquals("1023 B", formatSessionSize(1023))
        assertEquals(
            String.format(java.util.Locale.getDefault(), "%.1f KB", 1.0),
            formatSessionSize(1024),
        )
        assertEquals(
            String.format(java.util.Locale.getDefault(), "%.1f KB", 24.0),
            formatSessionSize(24 * 1024),
        )
        assertEquals(
            String.format(java.util.Locale.getDefault(), "%.1f MB", 1.0),
            formatSessionSize(1024L * 1024),
        )
        assertEquals(
            String.format(java.util.Locale.getDefault(), "%.1f GB", 1.0),
            formatSessionSize(1024L * 1024 * 1024),
        )
        assertEquals(
            String.format(java.util.Locale.getDefault(), "%.1f GB", 1024.0),
            formatSessionSize(1024L * 1024 * 1024 * 1024),
        )
        assertEquals(null, formatSessionSize(null))
        assertEquals(null, formatSessionSize(-1))
    }
    @Test
    fun relativeAgeBucketSelectsUnitAndQuantityAtBoundaries() {
        val now = 1_700_000_000_000L
        val minute = 60_000L
        val hour = 60 * minute
        val day = 24 * hour
        assertEquals(null, relativeAgeBucket(null, now))
        assertEquals(null, relativeAgeBucket(0L, now))
        assertEquals(null, relativeAgeBucket(-1L, now))
        // Future timestamps clamp to now; under a minute stays now.
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Now), relativeAgeBucket(now, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Now), relativeAgeBucket(now + 5_000L, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Now), relativeAgeBucket(now - minute + 1, now))
        // Minute -> hour -> day -> week boundaries pass the exact count.
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Minutes, 1), relativeAgeBucket(now - minute, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Minutes, 59), relativeAgeBucket(now - 59 * minute, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Hours, 1), relativeAgeBucket(now - hour, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Hours, 23), relativeAgeBucket(now - 23 * hour, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Days, 1), relativeAgeBucket(now - day, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Days, 6), relativeAgeBucket(now - 6 * day, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Weeks, 1), relativeAgeBucket(now - 7 * day, now))
        assertEquals(RelativeAgeBucket(RelativeAgeUnit.Weeks, 9), relativeAgeBucket(now - 69 * day, now))
        // Ten weeks and older fall through to the absolute timestamp path.
        assertEquals(
            RelativeAgeBucket(RelativeAgeUnit.OlderDays, 70),
            relativeAgeBucket(now - 70 * day, now),
        )
    }
}
