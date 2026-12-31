package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ContextUsedPopupTest {

    @Test
    fun slicesClampNegativeValuesAndKeepCategoryOrder() {
        val slices = contextUsedSlices(
            ContextUsedBreakdown(
                system = 40L,
                tools = -5L,
                conversation = 20L,
                toolResults = 0L,
                summary = 10L,
            ),
        )
        assertEquals(
            listOf(
                ContextUsedSlice(ContextUsedCategory.System, 40L),
                ContextUsedSlice(ContextUsedCategory.Conversation, 20L),
                ContextUsedSlice(ContextUsedCategory.Summary, 10L),
            ),
            slices,
        )
        assertTrue(contextUsedSlices(ContextUsedBreakdown()).isEmpty())
        assertTrue(
            contextUsedSlices(ContextUsedBreakdown(system = -1L, tools = -2L)).isEmpty(),
        )
    }

    @Test
    fun treemapCellsFillBoundsInProportionToTokens() {
        val slices = listOf(
            ContextUsedSlice(ContextUsedCategory.System, 40L),
            ContextUsedSlice(ContextUsedCategory.Tools, 20L),
            ContextUsedSlice(ContextUsedCategory.Conversation, 20L),
            ContextUsedSlice(ContextUsedCategory.ToolResults, 10L),
            ContextUsedSlice(ContextUsedCategory.Summary, 10L),
        )
        val width = 100f
        val height = 50f
        val cells = contextUsedTreemapCells(slices, width, height)
        assertEquals(slices.size, cells.size)
        val totalArea = width * height
        val areaSum = cells.sumOf { (it.width * it.height).toDouble() }
        assertEquals(totalArea.toDouble(), areaSum, 0.01)
        var tokenSum = 0L
        for (cell in cells) {
            tokenSum += cell.tokens
            assertTrue(cell.left >= 0f)
            assertTrue(cell.top >= 0f)
            assertTrue(cell.left + cell.width <= width + 0.001f)
            assertTrue(cell.top + cell.height <= height + 0.001f)
            val expectedArea = totalArea * cell.tokens / 100f
            val actualArea = cell.width * cell.height
            assertEquals(expectedArea.toDouble(), actualArea.toDouble(), 0.05)
        }
        assertEquals(100L, tokenSum)
    }

    @Test
    fun treemapCellsRejectEmptyAndDegenerateInputs() {
        val slice = ContextUsedSlice(ContextUsedCategory.System, 10L)
        assertTrue(contextUsedTreemapCells(emptyList(), 100f, 50f).isEmpty())
        assertTrue(contextUsedTreemapCells(listOf(slice), 0f, 50f).isEmpty())
        assertTrue(contextUsedTreemapCells(listOf(slice), 100f, -1f).isEmpty())
        val zeroSlice = ContextUsedSlice(ContextUsedCategory.Tools, 0L)
        assertTrue(contextUsedTreemapCells(listOf(zeroSlice), 100f, 50f).isEmpty())
    }

    @Test
    fun addedBarsCarryAddedTotalAndCacheSeriesInChronologicalOrder() {
        val usages = listOf(
            ContextTurnUsage(
                turnId = "b",
                startedAt = 200L,
                inputTokens = 30L,
                outputTokens = 10L,
                cacheReadTokens = 900L,
            ),
            ContextTurnUsage(
                turnId = "a",
                startedAt = 100L,
                inputTokens = 10L,
                outputTokens = 5L,
                cacheReadTokens = 400L,
            ),
            ContextTurnUsage(turnId = "c", startedAt = 300L, cacheReadTokens = 500L),
            ContextTurnUsage(turnId = "d", startedAt = 400L, inputTokens = -3L, outputTokens = 0L),
        )
        val bars = contextAddedBars(usages)
        assertEquals(listOf("a", "b"), bars.map { it.turnId })
        assertEquals(listOf(15L, 40L), bars.map { it.addedTokens })
        assertEquals(listOf(15L, 55L), bars.map { it.totalTokens })
        assertEquals(listOf(400L, 900L), bars.map { it.cacheTokens })
        // All three series share the largest value across the chart (900).
        assertEquals(15f / 900f, bars[0].addedFraction, 0.0001f)
        assertEquals(15f / 900f, bars[0].totalFraction, 0.0001f)
        assertEquals(400f / 900f, bars[0].cacheFraction, 0.0001f)
        assertEquals(40f / 900f, bars[1].addedFraction, 0.0001f)
        assertEquals(55f / 900f, bars[1].totalFraction, 0.0001f)
        assertEquals(1f, bars[1].cacheFraction, 0.0001f)
    }

    @Test
    fun chartTabsRescalePerSeriesAndCapWindowAtThirtyTurns() {
        // Wave 2: switching the series rescales to that series' own peak.
        val usages = (1..40).map { index ->
            ContextTurnUsage(
                turnId = "t$index",
                startedAt = index.toLong(),
                inputTokens = index.toLong(),
                outputTokens = 0L,
                cacheReadTokens = (41 - index).toLong(),
            )
        }
        val bars = contextAddedBars(usages)
        val window = contextChartWindow(bars)
        assertEquals(30, window.size)
        assertEquals("t11", window.first().turnId)
        assertEquals("t40", window.last().turnId)

        val addedPeak = window.indices.maxByOrNull { window[it].addedTokens } ?: -1
        assertEquals(addedPeak, contextBarPeak(window, ContextChartSeries.Added))
        val addedFractions = contextChartFractions(window, ContextChartSeries.Added)
        assertEquals(1f, addedFractions[addedPeak], 0.0001f)
        assertTrue(addedFractions.all { it in 0f..1f })

        val cachePeak = window.indices.maxByOrNull { window[it].cacheTokens } ?: -1
        assertEquals(cachePeak, contextBarPeak(window, ContextChartSeries.Cache))
        val cacheFractions = contextChartFractions(window, ContextChartSeries.Cache)
        assertEquals(1f, cacheFractions[cachePeak], 0.0001f)
        // Totals keep growing across the window, so the last bar peaks.
        assertEquals(
            window.size - 1,
            contextBarPeak(window, ContextChartSeries.Total),
        )
        assertEquals(0f, contextChartFractions(emptyList(), ContextChartSeries.Added).firstOrNull() ?: 0f)
        assertEquals(-1, contextBarPeak(emptyList(), ContextChartSeries.Added))
    }

    @Test
    fun groupSubtotalsSumOnlyTheirOwnSlices() {
        val slices = contextUsedSlices(
            ContextUsedBreakdown(
                system = 40L,
                tools = 10L,
                conversation = 20L,
                toolResults = 5L,
                summary = 0L,
            ),
        )
        assertEquals(50L, contextGroupSubtotal(slices, ContextUsedGroup.SetupRules))
        assertEquals(25L, contextGroupSubtotal(slices, ContextUsedGroup.Session))
        assertEquals(0L, contextGroupSubtotal(emptyList(), ContextUsedGroup.Session))
    }

    @Test
    fun addedBarsEmptyWithoutPositiveTokenCounts() {
        assertTrue(contextAddedBars(emptyList()).isEmpty())
        val onlyCache = listOf(
            ContextTurnUsage(turnId = "only-cache", startedAt = 1L, cacheReadTokens = 999L),
        )
        assertTrue(contextAddedBars(onlyCache).isEmpty())
    }

}
