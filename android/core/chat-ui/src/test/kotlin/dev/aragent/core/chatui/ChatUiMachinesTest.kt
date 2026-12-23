package dev.aragent.core.chatui

import androidx.compose.runtime.saveable.SaverScope
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatUiMachinesTest {

    // ---- diff stats suffix (OMP formatDiffStatsSuffix) ----

    private fun diffLines(vararg kinds: DiffKind): List<DiffLine> =
        kinds.mapIndexed { index, kind -> DiffLine(text = "line$index", kind = kind) }

    @Test
    fun diffStatsOfCountsAddedAndRemovedOnly() {
        val lines = diffLines(
            DiffKind.Added, DiffKind.Added, DiffKind.Removed, DiffKind.Context,
        )
        assertEquals(DiffStats(added = 2, removed = 1), diffStatsOf(lines))
        assertEquals(DiffStats(0, 0), diffStatsOf(null))
        assertEquals(DiffStats(0, 0), diffStatsOf(emptyList()))
    }

    @Test
    fun diffStatsSuffixShowsOnlyNonZeroParts() {
        assertEquals(
            " [+2/−1]",
            formatDiffStatsSuffix(diffLines(DiffKind.Added, DiffKind.Added, DiffKind.Removed)),
        )
        assertEquals(" [+2]", formatDiffStatsSuffix(diffLines(DiffKind.Added, DiffKind.Added)))
        assertEquals(" [−1]", formatDiffStatsSuffix(diffLines(DiffKind.Removed, DiffKind.Context)))
        assertEquals("", formatDiffStatsSuffix(diffLines(DiffKind.Context)))
        assertEquals("", formatDiffStatsSuffix(null))
        assertEquals("", formatDiffStatsSuffix(DiffStats(0, 0)))
    }

    @Test
    fun buildToolPresentationHeaderCarriesNumericDiffSuffix() {
        val tool = ToolRun(
            id = "call-1",
            name = "edit",
            args = """{"path":"src/Foo.kt"}""",
            output = "ok",
            running = false,
            detailsJson = """{"diff":"@@ -1,2 +1,3 @@\n-1|old\n+1|new\n+2|newer\n 1|ctx"}""",
        )
        assertEquals("Edit [+2/−1]", buildToolPresentation(tool).header)
    }

    @Test
    fun buildToolPresentationHeaderWithoutDiffHasNoSuffix() {
        val tool = ToolRun(
            id = "call-2",
            name = "read",
            args = """{"path":"src/Foo.kt"}""",
            output = "content",
            running = false,
        )
        assertEquals("Read", buildToolPresentation(tool).header)
    }

    @Test
    fun streamingDiffStripsTrailingPartialHunkLines() {
        val lines = listOf(
            DiffLine("ctx", DiffKind.Context),
            DiffLine("old", DiffKind.Removed),
            DiffLine("new", DiffKind.Added),
            DiffLine("partial", DiffKind.Removed),
            DiffLine("@@ -1,2 +1,2 @@", DiffKind.Context),
        )
        assertEquals(
            listOf("ctx", "old", "new"),
            stabilizeStreamingDiffLines(lines).map { it.text },
        )
        val onlyRemoved = listOf(DiffLine("a", DiffKind.Removed), DiffLine("b", DiffKind.Removed))
        assertEquals(1, stabilizeStreamingDiffLines(onlyRemoved).size)
        val clean = listOf(DiffLine("a", DiffKind.Removed), DiffLine("b", DiffKind.Context))
        assertEquals(clean, stabilizeStreamingDiffLines(clean))
    }

    // ---- grouped expansion reducer ----

    @Test
    fun parentTapWithoutOpenChildrenTogglesParent() {
        assertEquals(
            GroupExpansion(parentOpen = true),
            groupExpansionOnParentTap(GroupExpansion(parentOpen = false)),
        )
        assertEquals(
            GroupExpansion(parentOpen = false),
            groupExpansionOnParentTap(GroupExpansion(parentOpen = true)),
        )
    }

    @Test
    fun parentTapWithOpenChildrenClosesEverythingAndClears() {
        val state = GroupExpansion(parentOpen = true, openChildren = setOf("a", "b"))
        assertEquals(
            GroupExpansion(parentOpen = false, openChildren = emptySet()),
            groupExpansionOnParentTap(state),
        )
    }

    @Test
    fun childTapWithClosedParentOpensOnlyParent() {
        assertEquals(
            GroupExpansion(parentOpen = true, openChildren = emptySet()),
            groupExpansionOnChildTap(GroupExpansion(parentOpen = false), "a"),
        )
    }

    @Test
    fun childTapWithOpenParentTogglesOnlyThatChild() {
        val open = GroupExpansion(parentOpen = true)
        val withA = groupExpansionOnChildTap(open, "a")
        assertEquals(GroupExpansion(true, setOf("a")), withA)
        val withAB = groupExpansionOnChildTap(withA, "b")
        assertEquals(GroupExpansion(true, setOf("a", "b")), withAB)
        // Tapping an open child closes just that child; parent stays open.
        assertEquals(GroupExpansion(true, setOf("b")), groupExpansionOnChildTap(withAB, "a"))
        assertEquals(GroupExpansion(true, emptySet()), groupExpansionOnChildTap(withA, "a"))
    }

    @Test
    fun closeReopenCycleDoesNotResurrectChildren() {
        var state = GroupExpansion()
        state = groupExpansionOnChildTap(state, "a") // closed parent -> opens parent only
        state = groupExpansionOnChildTap(state, "a") // opens child a
        assertEquals(GroupExpansion(true, setOf("a")), state)
        state = groupExpansionOnParentTap(state) // closes everything, clears children
        assertEquals(GroupExpansion(false, emptySet()), state)
        state = groupExpansionOnParentTap(state) // reopens parent bare
        assertEquals(GroupExpansion(true, emptySet()), state)
    }

    // ---- threshold scroll gate ----

    @Test
    fun gateAbsorbsLeftoverBelowThreshold() {
        val gate = ThresholdScrollGate(thresholdPx = 120f)
        assertEquals(-30f, gate.onPostScrollY(consumedY = -50f, availableY = -30f))
        assertEquals(-80f, gate.accumulatedPx)
    }

    @Test
    fun gatePassesLeftoverOnceThresholdCrossed() {
        val gate = ThresholdScrollGate(thresholdPx = 120f)
        gate.onPostScrollY(consumedY = -50f, availableY = -30f)
        // Crossing event: accumulated distance reaches past the threshold,
        // so this leftover already goes to the parent.
        assertEquals(0f, gate.onPostScrollY(consumedY = -30f, availableY = -30f))
        assertEquals(0f, gate.onPostScrollY(consumedY = -10f, availableY = -10f))
    }

    @Test
    fun gatePassesAtExactlyThreshold() {
        val gate = ThresholdScrollGate(thresholdPx = 120f)
        assertEquals(0f, gate.onPostScrollY(consumedY = -120f, availableY = -5f))
    }

    @Test
    fun gateCountsUnusedLeftoverDragAtInnerEdge() {
        val gate = ThresholdScrollGate(thresholdPx = 120f)
        // Inner scroll exhausted (nothing consumed): the leftover drag
        // itself accumulates toward the threshold.
        assertEquals(-100f, gate.onPostScrollY(consumedY = 0f, availableY = -100f))
        assertEquals(0f, gate.onPostScrollY(consumedY = 0f, availableY = -30f))
    }

    @Test
    fun gateRestartsAccumulationOnDirectionChange() {
        val gate = ThresholdScrollGate(thresholdPx = 120f)
        gate.onPostScrollY(consumedY = -100f, availableY = 0f)
        assertEquals(-100f, gate.accumulatedPx)
        // Reverse drag replaces (not extends) the accumulation.
        assertEquals(10f, gate.onPostScrollY(consumedY = 10f, availableY = 10f))
        assertEquals(20f, gate.accumulatedPx)
    }

    @Test
    fun gateResetRestoresAbsorption() {
        val gate = ThresholdScrollGate(thresholdPx = 120f)
        gate.onPostScrollY(consumedY = -200f, availableY = -10f)
        assertEquals(0f, gate.onPostScrollY(consumedY = -10f, availableY = -10f))
        gate.reset()
        assertEquals(0f, gate.accumulatedPx)
        assertEquals(-10f, gate.onPostScrollY(consumedY = -10f, availableY = -10f))
    }

    // ---- per-message prompt token segment (footer formula) ----

    @Test
    fun messagePromptTokensFoldsCacheWriteIntoInSegment() {
        assertEquals(125L, messagePromptTokens(tokensIn = 100L, cacheWrite = 25L))
        assertEquals(100L, messagePromptTokens(tokensIn = 100L, cacheWrite = null))
        assertEquals(null, messagePromptTokens(tokensIn = null, cacheWrite = 25L))
        assertEquals(null, messagePromptTokens(tokensIn = null, cacheWrite = null))
        assertTrue(messagePromptTokens(0L, 0L) == 0L)
    }

    // ---- group expansion saver round-trip ----

    @Test
    fun groupExpansionSaverRoundTripsOpenChildren() {
        val saver = groupExpansionSaver()
        val scope = object : SaverScope {
            override fun canBeSaved(value: Any): Boolean = true
        }
        val original = GroupExpansion(parentOpen = true, openChildren = setOf("a", "b"))
        assertEquals(original, saver.restore(saver.run { with(scope) { save(original) } }!!))
        val closed = GroupExpansion()
        assertEquals(closed, saver.restore(saver.run { with(scope) { save(closed) } }!!))
    }

    // ---- scroll connection: fling sources never feed the gate ----

    @Test
    fun connectionIgnoresSideEffectDeltasAndResetsOnPostFling() = runBlocking {
        val gate = ThresholdScrollGate(thresholdPx = 120f)
        val connection = thresholdScrollConnectionFor(gate)
        // User drag below threshold: leftover absorbed.
        val absorbed = connection.onPostScroll(
            Offset(0f, -50f), Offset(0f, -10f), NestedScrollSource.UserInput,
        )
        assertEquals(Offset(0f, -10f), absorbed)
        // Fling (SideEffect) delta beyond threshold must not feed or
        // open the gate for the next drag.
        val fling = connection.onPostScroll(
            Offset(0f, -500f), Offset(0f, -500f), NestedScrollSource.SideEffect,
        )
        assertEquals(Offset.Zero, fling)
        assertEquals(-60f, gate.accumulatedPx)
        // Next user drag is still absorbed (gate not stuck open).
        val stillAbsorbed = connection.onPostScroll(
            Offset(0f, -10f), Offset(0f, -5f), NestedScrollSource.UserInput,
        )
        assertEquals(Offset(0f, -5f), stillAbsorbed)
        // onPostFling resets accumulation for the next gesture.
        connection.onPostFling(
            androidx.compose.ui.unit.Velocity.Zero,
            androidx.compose.ui.unit.Velocity.Zero,
        )
        assertEquals(0f, gate.accumulatedPx)
    }

    // ---- turn digest: feed-style grouping (context run / same-name run) ----

    private fun digestTool(id: String, name: String): ToolRun = ToolRun(
        id = id,
        name = name,
        args = "",
        output = "x",
        running = false,
    )

    @Test
    fun digestContextRunGroupsTogether() {
        val tools = listOf(
            digestTool("t1", "read"),
            digestTool("t2", "grep"),
            digestTool("t3", "glob"),
            digestTool("t4", "bash"),
        )
        assertEquals(
            listOf(listOf("t1", "t2", "t3"), listOf("t4")),
            groupDigestTools(tools).map { group -> group.map { it.id } },
        )
    }

    @Test
    fun digestSameNameRunGroupsAndSinglesStay() {
        val tools = listOf(
            digestTool("t1", "bash"),
            digestTool("t2", "bash"),
            digestTool("t3", "eval"),
        )
        assertEquals(
            listOf(listOf("t1", "t2"), listOf("t3")),
            groupDigestTools(tools).map { group -> group.map { it.id } },
        )
        val singles = listOf(
            digestTool("t1", "read"),
            digestTool("t2", "bash"),
            digestTool("t3", "eval"),
        )
        assertEquals(
            listOf(listOf("t1"), listOf("t2"), listOf("t3")),
            groupDigestTools(singles).map { group -> group.map { it.id } },
        )
    }

    @Test
    fun digestContextRunBreaksOnNonContextTool() {
        val tools = listOf(
            digestTool("t1", "read"),
            digestTool("t2", "read"),
            digestTool("t3", "bash"),
            digestTool("t4", "read"),
        )
        assertEquals(
            listOf(listOf("t1", "t2"), listOf("t3"), listOf("t4")),
            groupDigestTools(tools).map { group -> group.map { it.id } },
        )
    }
}
