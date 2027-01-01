package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ToolContainerTest {
    // ---- header layout decision (real measured widths) ----

    @Test
    fun headerLayoutFitsWithoutArrow() {
        val decision = computeToolHeaderLayout(
            totalWidthPx = 600f,
            titleWidthPx = 60f,
            spinnerWidthPx = 0f,
            trailingWidthPx = 80f,
            chevronWidthPx = 48f,
            arrowWidthPx = 48f,
            gapPx = 4f,
            inputIntrinsicWidthPx = 100f,
            hasInput = true,
            outputOverflows = false,
            truncated = false,
            tabCount = 1,
            hasExpandAction = true,
            expanded = false,
        )
        assertFalse(decision.showExpandArrow)
        assertFalse(decision.inputOverflows)
        assertFalse(decision.relocateInputToCompartment)
    }

    @Test
    fun headerLayoutShowsArrowForOutputOverflowTruncationAndTabs() {
        // Wave 1.1: the FullView arrow is expanded-only.
        fun decide(output: Boolean, truncated: Boolean, tabs: Int) = computeToolHeaderLayout(
            totalWidthPx = 600f,
            titleWidthPx = 60f,
            spinnerWidthPx = 0f,
            trailingWidthPx = 80f,
            chevronWidthPx = 48f,
            arrowWidthPx = 48f,
            gapPx = 4f,
            inputIntrinsicWidthPx = 100f,
            hasInput = true,
            outputOverflows = output,
            truncated = truncated,
            tabCount = tabs,
            hasExpandAction = true,
            expanded = true,
        )
        assertTrue(decide(output = true, truncated = false, tabs = 1).showExpandArrow)
        assertTrue(decide(output = false, truncated = true, tabs = 1).showExpandArrow)
        assertTrue(decide(output = false, truncated = false, tabs = 2).showExpandArrow)
        assertFalse(decide(output = false, truncated = false, tabs = 1).showExpandArrow)
    }

    @Test
    fun headerLayoutHidesArrowWhenCollapsedEvenWithOverflow() {
        // Wave 1.1: never on collapsed rows — not for output overflow,
        // truncation, tabs, or a header input that does not fit; and
        // the collapsed slot is not narrowed by a phantom arrow.
        val decision = computeToolHeaderLayout(
            totalWidthPx = 300f,
            titleWidthPx = 60f,
            spinnerWidthPx = 0f,
            trailingWidthPx = 80f,
            chevronWidthPx = 48f,
            arrowWidthPx = 48f,
            gapPx = 4f,
            inputIntrinsicWidthPx = 100f,
            hasInput = true,
            outputOverflows = true,
            truncated = true,
            tabCount = 3,
            hasExpandAction = true,
            expanded = false,
        )
        assertFalse(decision.showExpandArrow)
        assertEquals(100f, decision.inputAvailablePx, 0.01f)
        assertFalse(decision.inputOverflows)
    }

    @Test
    fun headerLayoutHidesArrowWithoutExpandAction() {
        val decision = computeToolHeaderLayout(
            totalWidthPx = 300f,
            titleWidthPx = 60f,
            spinnerWidthPx = 14f,
            trailingWidthPx = 80f,
            chevronWidthPx = 48f,
            arrowWidthPx = 48f,
            gapPx = 4f,
            inputIntrinsicWidthPx = 400f,
            hasInput = true,
            outputOverflows = true,
            truncated = true,
            tabCount = 3,
            hasExpandAction = false,
            expanded = true,
        )
        assertFalse(decision.showExpandArrow)
        assertTrue(decision.inputOverflows)
    }

    @Test
    fun headerLayoutRelocatesInputWhenExpandedItOverflows() {
        val collapsed = computeToolHeaderLayout(
            totalWidthPx = 320f,
            titleWidthPx = 60f,
            spinnerWidthPx = 0f,
            trailingWidthPx = 100f,
            chevronWidthPx = 48f,
            arrowWidthPx = 48f,
            gapPx = 4f,
            inputIntrinsicWidthPx = 500f,
            hasInput = true,
            outputOverflows = false,
            truncated = false,
            tabCount = 1,
            hasExpandAction = true,
            expanded = false,
        )
        val expanded = computeToolHeaderLayout(
            totalWidthPx = 320f,
            titleWidthPx = 60f,
            spinnerWidthPx = 0f,
            trailingWidthPx = 100f,
            chevronWidthPx = 48f,
            arrowWidthPx = 48f,
            gapPx = 4f,
            inputIntrinsicWidthPx = 500f,
            hasInput = true,
            outputOverflows = false,
            truncated = false,
            tabCount = 1,
            hasExpandAction = true,
            expanded = true,
        )
        assertTrue(collapsed.inputOverflows)
        // Wave 1.1: collapsed rows never show the arrow.
        assertFalse(collapsed.showExpandArrow)
        assertFalse(collapsed.relocateInputToCompartment)
        assertTrue(expanded.relocateInputToCompartment)
    }

    @Test
    fun headerLayoutKeepsFittingExpandedInputInHeader() {
        val decision = computeToolHeaderLayout(
            totalWidthPx = 600f,
            titleWidthPx = 60f,
            spinnerWidthPx = 0f,
            trailingWidthPx = 80f,
            chevronWidthPx = 48f,
            arrowWidthPx = 48f,
            gapPx = 4f,
            inputIntrinsicWidthPx = 100f,
            hasInput = true,
            outputOverflows = true,
            truncated = false,
            tabCount = 1,
            hasExpandAction = true,
            expanded = true,
        )
        assertTrue(decision.showExpandArrow)
        assertFalse(decision.inputOverflows)
        assertFalse(decision.relocateInputToCompartment)
    }

    @Test
    fun headerLayoutDeductsArrowWidthBeforeFinalOverflowVerdict() {
        val withoutArrow = computeToolHeaderLayout(
            totalWidthPx = 300f,
            titleWidthPx = 60f,
            spinnerWidthPx = 0f,
            trailingWidthPx = 80f,
            chevronWidthPx = 48f,
            arrowWidthPx = 48f,
            gapPx = 4f,
            inputIntrinsicWidthPx = 100f,
            hasInput = true,
            outputOverflows = true,
            truncated = false,
            tabCount = 1,
            hasExpandAction = true,
            expanded = true,
        )
        // base = 60 + 80 + 48 + 3 gaps (12) = 200 -> 100 slot; arrow adds 52
        // so the remaining slot is 48 and the 100px input overflows.
        assertTrue(withoutArrow.showExpandArrow)
        assertEquals(48f, withoutArrow.inputAvailablePx, 0.01f)
        assertTrue(withoutArrow.inputOverflows)
    }

    @Test
    fun headerLayoutWithoutInputDoesNotOverflow() {
        val decision = computeToolHeaderLayout(
            totalWidthPx = 300f,
            titleWidthPx = 60f,
            spinnerWidthPx = 0f,
            trailingWidthPx = 80f,
            chevronWidthPx = 48f,
            arrowWidthPx = 48f,
            gapPx = 4f,
            inputIntrinsicWidthPx = 0f,
            hasInput = false,
            outputOverflows = false,
            truncated = false,
            tabCount = 1,
            hasExpandAction = true,
            expanded = false,
        )
        assertFalse(decision.inputOverflows)
        assertFalse(decision.showExpandArrow)
    }

    // ---- floating Wrap button predicate (wave 1.1) ----

    @Test
    fun wrapButtonShowsForLongLineTextualOutput() {
        assertTrue(
            toolOutputWrapButtonVisible(
                hasOutput = true,
                hasLongLine = true,
                isSingleLineError = false,
                excludedToolOutput = false,
            ),
        )
        assertTrue(outputHasLongLine("short\n" + "x".repeat(TOOL_WRAP_LONG_LINE_MIN_CHARS + 1)))
        assertFalse(outputHasLongLine("short lines only"))
        assertFalse(outputHasLongLine(""))
    }

    @Test
    fun wrapButtonNeverShowsForSingleLineErrorEmptyGlobOrMultiRead() {
        // Single-line error.
        assertFalse(
            toolOutputWrapButtonVisible(
                hasOutput = true,
                hasLongLine = true,
                isSingleLineError = true,
                excludedToolOutput = false,
            ),
        )
        // Empty output.
        assertFalse(
            toolOutputWrapButtonVisible(
                hasOutput = false,
                hasLongLine = true,
                isSingleLineError = false,
                excludedToolOutput = false,
            ),
        )
        // Glob / multi-file Read (caller-folded exclusion).
        assertFalse(
            toolOutputWrapButtonVisible(
                hasOutput = true,
                hasLongLine = true,
                isSingleLineError = false,
                excludedToolOutput = true,
            ),
        )
        // No long line: nothing to rewrap.
        assertFalse(
            toolOutputWrapButtonVisible(
                hasOutput = true,
                hasLongLine = false,
                isSingleLineError = false,
                excludedToolOutput = false,
            ),
        )
    }

    // ---- multi-file Read header / outline gutter / Glob cap (wave 1.2) ----

    @Test
    fun collapsedMultiReadHeaderShowsFirstPlusRest() {
        assertEquals("a.kt +2", collapsedReadHeader(listOf("a.kt", "b.kt", "c.kt")))
        assertEquals("a.kt +1", collapsedReadHeader(listOf("a.kt", "b.kt")))
        assertEquals("a.kt", collapsedReadHeader(listOf("a.kt")))
        assertNull(collapsedReadHeader(emptyList()))
        assertNull(collapsedReadHeader(listOf("")))
    }

    @Test
    fun outlineReadsHideSyntheticGutter() {
        assertTrue(isOutlineReadTarget("src/App.kt:outline"))
        assertTrue(isOutlineReadTarget("src/App.kt:OUTLINE"))
        assertFalse(isOutlineReadTarget("src/App.kt:10-55"))
        assertFalse(isOutlineReadTarget("src/App.kt"))
        // Bodies already carrying `[lines a-b]` ranges hide the gutter
        // even without an `:outline` selector.
        val outlineBody = listOf("[lines 1-2] fun a() {", "[lines 3-3] fun b() }")
        assertTrue(readLinesCarryOwnRanges(outlineBody))
        assertTrue(readShouldHideGutter("src/App.kt:outline", outlineBody))
        assertTrue(readShouldHideGutter("src/App.kt", outlineBody))
        // Ordinary ranged reads keep the synthetic gutter.
        assertFalse(readShouldHideGutter("src/App.kt:10-55", listOf("val x = 1", "val y = 2")))
        assertFalse(readShouldHideGutter(null, emptyList()))
    }

    @Test
    fun globVisiblePathsCapsCompositionAtSixty() {
        val many = (1..300).map { "dir/file$it.kt" }
        val capped = globVisiblePaths(many)
        assertEquals(GLOB_COMPOSED_PATH_LIMIT, capped.paths.size)
        assertEquals("dir/file1.kt", capped.paths.first())
        assertEquals("dir/file60.kt", capped.paths.last())
        assertEquals(240, capped.hiddenCount)
        val few = globVisiblePaths(listOf("a.kt", "b.kt"))
        assertEquals(listOf("a.kt", "b.kt"), few.paths)
        assertEquals(0, few.hiddenCount)
        assertEquals(0, globVisiblePaths(many, limit = 300).hiddenCount)
    }

    @Test
    fun scrollBottomFadeOnlyWhileForwardScrollable() {
        assertTrue(scrollCanShowBottomFade(scrollValue = 0, scrollMaxValue = 100))
        assertTrue(scrollCanShowBottomFade(scrollValue = 99, scrollMaxValue = 100))
        assertFalse(scrollCanShowBottomFade(scrollValue = 100, scrollMaxValue = 100))
        assertFalse(scrollCanShowBottomFade(scrollValue = 0, scrollMaxValue = 0))
    }

    // ---- nested scroll consume/yield decision ----

    @Test
    fun nestedScrollYieldsWhenBodyCannotScroll() {
        // maxValue == 0: short block never intercepts the feed gesture.
        assertEquals(0f, nestedScrollConsumeY(availableY = 30f, scrollValue = 0, scrollMaxValue = 0), 0f)
        assertEquals(0f, nestedScrollConsumeY(availableY = -30f, scrollValue = 0, scrollMaxValue = 0), 0f)
    }

    @Test
    fun nestedScrollYieldsAtScrollBoundaries() {
        // Positive y = finger down = scroll toward offset 0; at top it yields.
        assertEquals(0f, nestedScrollConsumeY(availableY = 20f, scrollValue = 0, scrollMaxValue = 100), 0f)
        // Negative y = finger up = scroll toward max; at bottom it yields.
        assertEquals(0f, nestedScrollConsumeY(availableY = -20f, scrollValue = 100, scrollMaxValue = 100), 0f)
    }

    @Test
    fun nestedScrollConsumesWhenBodyCanMoveTowardGesture() {
        assertEquals(20f, nestedScrollConsumeY(availableY = 20f, scrollValue = 40, scrollMaxValue = 100), 0f)
        assertEquals(-20f, nestedScrollConsumeY(availableY = -20f, scrollValue = 40, scrollMaxValue = 100), 0f)
        // Partial remaining range is still consumed only in that direction.
        assertEquals(20f, nestedScrollConsumeY(availableY = 20f, scrollValue = 1, scrollMaxValue = 100), 0f)
    }

    // ---- expand toggle ordering (USER_INSPECTING before flip) ----

    @Test
    fun expandToggleFiresInspectHookBeforeStateChange() {
        val events = ArrayList<String>()
        var seenDuringHook = true
        var expanded = false
        var followState = "PINNED_FOLLOW"
        val next = runToolExpandToggle(
            current = expanded,
            onBeforeStateChange = {
                events += "inspect:expanded=$expanded"
                seenDuringHook = expanded
                followState = "USER_INSPECTING"
            },
            onStateChange = {
                events += "state:$it:follow=$followState"
                expanded = it
            },
        )
        assertFalse(seenDuringHook)
        assertTrue(next)
        assertTrue(expanded)
        assertEquals(
            listOf("inspect:expanded=false", "state:true:follow=USER_INSPECTING"),
            events,
        )
    }

    @Test
    fun expandToggleCollapseAlsoRunsInspectHookFirst() {
        val events = ArrayList<String>()
        val next = runToolExpandToggle(
            current = true,
            onBeforeStateChange = { events += "inspect" },
            onStateChange = { events += "state:$it" },
        )
        assertFalse(next)
        assertEquals(listOf("inspect", "state:false"), events)
    }

    // ---- output overflow estimate + meta pill width ----

    @Test
    fun outputOverflowsCappedMatchesFullEstimateOnAllVerbatimShapes() {
        val texts = listOf(
            "",
            "a",
            "a\n",
            "\n",
            "a\n\n",
            "\n\na",
            "short\nlines",
            "x".repeat(25) + "\n" + "y".repeat(5),
            (1..40).joinToString("\n") { "line-$it-" + "z".repeat(it % 23) },
        )
        val heights = listOf(18f, 0f, -1f)
        val ceilings = listOf(232f, 30f, 0f)
        for (text in texts) {
            for (lineHeight in heights) {
                for (ceiling in ceilings) {
                    assertOverflowParity(text, lineHeight, ceiling)
                }
            }
        }
    }

    private fun overflowReferenceMeasure(line: String): Int = (line.length / 10) + 1

    private fun assertOverflowParity(text: String, lineHeightDp: Float, maxHeightDp: Float) {
        fun reference(truncated: Boolean): Boolean =
            truncated || toolOutputOverflowsEstimate(
                lineCount = splitVerbatimLines(text).sumOf { overflowReferenceMeasure(it).coerceAtLeast(1) },
                lineHeightDp = lineHeightDp,
                maxHeightDp = maxHeightDp,
                truncated = false,
            )
        for (truncated in listOf(false, true)) {
            assertEquals(
                "text=${text.take(20)} lh=$lineHeightDp max=$maxHeightDp trunc=$truncated",
                reference(truncated),
                toolOutputOverflowsCapped(text, lineHeightDp, maxHeightDp, truncated) { overflowReferenceMeasure(it) },
            )
        }
    }

    @Test
    fun outputOverflowsCappedStopsMeasuringAtThreshold() {
        val huge = (1..10_000).joinToString("\n") { "line $it" }
        var measured = 0
        val overflow = toolOutputOverflowsCapped(
            text = huge,
            lineHeightDp = 18f,
            maxHeightDp = 232f,
            truncated = false,
        ) {
            measured++
            1
        }
        assertTrue(overflow)
        // 13 visual lines * 18dp = 234dp > 232dp -> stop at the crossing.
        assertEquals(13, measured)

        var truncatedMeasured = 0
        assertTrue(
            toolOutputOverflowsCapped(huge, 18f, 232f, truncated = true) {
                truncatedMeasured++
                1
            },
        )
        assertEquals(0, truncatedMeasured)

        var smallMeasured = 0
        assertFalse(
            toolOutputOverflowsCapped("a\nb\nc", 18f, 232f, truncated = false) {
                smallMeasured++
                1
            },
        )
        assertEquals(3, smallMeasured)
    }

    @Test
    fun outputOverflowsCappedIsStableAcrossRepeatedCalls() {
        val text = (1..500).joinToString("\n") { "row $it " + "w".repeat(it % 17) }
        fun run(): Pair<Boolean, Int> {
            var measured = 0
            val result = toolOutputOverflowsCapped(text, 18f, 232f, truncated = false) { line ->
                measured++
                (line.length / 12) + 1
            }
            return result to measured
        }
        val first = run()
        val second = run()
        assertEquals(first, second)
        assertTrue(first.first)
        assertTrue(first.second <= 13)
    }

    @Test
    fun outputOverflowEstimateUsesLinesAndCeiling() {
        assertTrue(
            toolOutputOverflowsEstimate(
                lineCount = 20, lineHeightDp = 18f, maxHeightDp = 232f, truncated = false,
            ),
        )
        assertFalse(
            toolOutputOverflowsEstimate(
                lineCount = 5, lineHeightDp = 18f, maxHeightDp = 232f, truncated = false,
            ),
        )
        assertTrue(
            toolOutputOverflowsEstimate(
                lineCount = 1, lineHeightDp = 18f, maxHeightDp = 232f, truncated = true,
            ),
        )
        assertFalse(
            toolOutputOverflowsEstimate(
                lineCount = 0, lineHeightDp = 18f, maxHeightDp = 232f, truncated = false,
            ),
        )
    }

    @Test
    fun metaPillWidthIncludesPaddingIconAndGap() {
        assertEquals(
            30f,
            metaPillWidthPx(10f, hasIcon = false, horizontalPaddingPx = 10f, iconSizePx = 13f, iconGapPx = 4f),
            0f,
        )
        assertEquals(
            47f,
            metaPillWidthPx(10f, hasIcon = true, horizontalPaddingPx = 10f, iconSizePx = 13f, iconGapPx = 4f),
            0f,
        )
        assertEquals(
            33f,
            metaPillWidthPx(0f, hasIcon = true, horizontalPaddingPx = 10f, iconSizePx = 13f, iconGapPx = 4f),
            0f,
        )
    }

    // ---- read rows: path + range seam ----

    @Test
    fun readTargetSplitPathAndRange() {
        assertEquals("10-55", toolReadTargetRange("src/App.kt:10-55"))
        assertNull(toolReadTargetRange("src/App.kt"))
        assertEquals("src/App.kt", toolReadTargetPath("src/App.kt:10-55"))
        assertEquals("src/App.kt", toolReadTargetPath("src/App.kt"))
        assertEquals(10, toolReadStartLine("10-55"))
        assertEquals(1, toolReadStartLine(null))
        assertEquals(1, toolReadStartLine("-3"))
    }

    @Test
    fun readFullViewTabIndexMatchesFileOrBasePath() {
        val sections = listOf(
            "src/A.kt:1-10" to listOf("a"),
            "src/B.kt:10-55" to listOf("b"),
            null to listOf("note"),
        )
        assertEquals(0, readFullViewTabIndex(sections, "src/A.kt:1-10"))
        assertEquals(1, readFullViewTabIndex(sections, "src/B.kt:10-55"))
        assertEquals(1, readFullViewTabIndex(sections, "src/B.kt"))
        assertEquals(0, readFullViewTabIndex(sections, "src/Unknown.kt"))
        assertEquals(0, readFullViewTabIndex(emptyList(), "src/A.kt"))
    }

    // ---- task live current tool pill ----

    @Test
    fun contextHeaderPercentSuffixNeverFabricatesZeroWhenUnknown() {
        assertEquals("", contextPopupHeaderPercentSuffix(null))
        assertEquals("", contextPopupHeaderPercentSuffix(ContextProviderTotal(tokens = 12_345L, percent = null)))
        assertEquals(" · 42%", contextPopupHeaderPercentSuffix(ContextProviderTotal(tokens = 12_345L, percent = 42)))
        assertEquals(
            " · <1%",
            contextPopupHeaderPercentSuffix(ContextProviderTotal(tokens = 12_345L, percent = 0)),
        )
    }

    @Test
    fun taskCurrentToolParsesLastProgressLine() {
        val progress = """
            [child-1] read src/App.kt
            [child-1] grep TODO
            [child-1] bash cargo test
        """.trimIndent()
        assertEquals("bash", taskCurrentToolFromProgress(progress))
        assertEquals("grep", taskCurrentToolFromProgress("[child-1] grep TODO"))
        assertEquals("bash", taskCurrentToolFromProgress("bash ls"))
        assertNull(taskCurrentToolFromProgress("   \n  "))
        assertNull(taskCurrentToolFromProgress(""))
    }
}
