package dev.aragent.core.chatui

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Att45 step 1 contract pins for the output-only header layout: the
 * header never renders input text, so the expand-arrow verdict comes
 * solely from output overflow, truncation, tab count, and the expand
 * action.
 */
class Att45ToolUiTest {

    private fun decide(
        outputOverflows: Boolean,
        truncated: Boolean = false,
        tabCount: Int = 1,
        hasExpandAction: Boolean = true,
        expanded: Boolean = true,
    ) = computeToolHeaderLayout(
        outputOverflows = outputOverflows,
        truncated = truncated,
        tabCount = tabCount,
        hasExpandAction = hasExpandAction,
        expanded = expanded,
    )

    @Test
    fun collapsedRowsNeverShowExpandArrow() {
        assertFalse(
            decide(outputOverflows = true, truncated = true, tabCount = 3, expanded = false)
                .showExpandArrow,
        )
    }

    @Test
    fun expandedArrowNeedsOutputOverflowAndAction() {
        assertTrue(decide(outputOverflows = true).showExpandArrow)
        assertFalse(decide(outputOverflows = true, hasExpandAction = false).showExpandArrow)
        assertFalse(decide(outputOverflows = false).showExpandArrow)
    }
}
