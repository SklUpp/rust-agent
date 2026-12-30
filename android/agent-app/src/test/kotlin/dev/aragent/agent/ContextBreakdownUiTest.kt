package dev.aragent.agent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ContextBreakdownUiTest {
    private fun breakdown(
        system: Long = 0L,
        tools: Long = 0L,
        conversation: Long = 0L,
        toolResults: Long = 0L,
        summary: Long = 0L,
    ) = ContextBreakdown(
        system = system,
        tools = tools,
        conversation = conversation,
        toolResults = toolResults,
        summary = summary,
        estimated = true,
    )

    @Test
    fun slicesUseNonZeroProportionsThatSumToOne() {
        val slices = contextBreakdownSlices(
            breakdown(
                system = 40L,
                tools = 20L,
                conversation = 20L,
                toolResults = 10L,
                summary = 10L,
            ),
        )
        assertEquals(5, slices.size)
        assertEquals(1.0, slices.sumOf { it.fraction.toDouble() }, 0.0001)
        assertEquals(ContextBreakdownCategory.System, slices[0].category)
        assertEquals(0.4f, slices[0].fraction, 0.0001f)
        assertEquals(0.1f, slices[3].fraction, 0.0001f)
        assertEquals(0.1f, slices[4].fraction, 0.0001f)
    }

    @Test
    fun zeroTotalYieldsNoSlicesAndEmptySegmentsAreSkipped() {
        assertTrue(contextBreakdownSlices(breakdown()).isEmpty())
        assertTrue(contextBreakdownSlices(breakdown(system = -10L)).isEmpty())
        val slices = contextBreakdownSlices(breakdown(conversation = 30L, summary = 10L))
        assertEquals(
            listOf(ContextBreakdownCategory.Conversation, ContextBreakdownCategory.Summary),
            slices.map { it.category },
        )
        assertEquals(0.75f, slices[0].fraction, 0.0001f)
        assertEquals(0.25f, slices[1].fraction, 0.0001f)
    }
}
