package dev.aragent.core.chatui

import androidx.compose.runtime.saveable.SaverScope
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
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
            "+2/-1",
            formatDiffStatsSuffix(diffLines(DiffKind.Added, DiffKind.Added, DiffKind.Removed)),
        )
        assertEquals("+2", formatDiffStatsSuffix(diffLines(DiffKind.Added, DiffKind.Added)))
        assertEquals("-1", formatDiffStatsSuffix(diffLines(DiffKind.Removed, DiffKind.Context)))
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
        assertEquals("Edit: src/Foo.kt +2/-1", buildToolPresentation(tool).header)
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
        assertEquals("Read (1 file)", buildToolPresentation(tool).header)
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

    // ---- fold alpha: hidden until the block is mostly open ----

    @Test
    fun foldContentAlphaStaysHiddenUntil55PercentOpen() {
        assertEquals(0f, foldContentAlpha(0f), 0.0001f)
        assertEquals(0f, foldContentAlpha(0.54f), 0.0001f)
        assertEquals(0f, foldContentAlpha(0.55f), 0.0001f)
        assertEquals(0.5f, foldContentAlpha(0.775f), 0.0001f)
        assertEquals(1f, foldContentAlpha(1f), 0.0001f)
        assertEquals(1f, foldContentAlpha(1.2f), 0.0001f)
        assertEquals(0f, foldContentAlpha(-0.5f), 0.0001f)
    }

    // ---- tool status indicator kinds and aggregation ----

    @Test
    fun toolStatusKindMapsRunState() {
        val base = ToolRun(id = "t", name = "read", args = "{}", running = true)
        assertEquals(ToolStatusKind.Running, toolStatusKind(base))
        assertEquals(ToolStatusKind.Succeeded, toolStatusKind(base.copy(running = false)))
        assertEquals(
            ToolStatusKind.Failed,
            toolStatusKind(base.copy(running = false, isError = true)),
        )
        // Benign skips are failures for presentation (red border).
        assertEquals(
            ToolStatusKind.Failed,
            toolStatusKind(base.copy(running = false, isError = true, errorCode = "cancelled")),
        )
    }

    @Test
    fun aggregateToolStatusKindRunningThenFailedThenDone() {
        val ok = ToolRun(id = "1", name = "read", args = "{}", running = false)
        val failed = ok.copy(id = "2", isError = true)
        val running = ok.copy(id = "3", running = true)
        val cancelled = ok.copy(id = "4", isError = true, errorCode = "cancelled")
        assertEquals(ToolStatusKind.Pending, aggregateToolStatusKind(emptyList()))
        assertEquals(ToolStatusKind.Succeeded, aggregateToolStatusKind(listOf(ok, ok.copy(id = "5"))))
        assertEquals(ToolStatusKind.Failed, aggregateToolStatusKind(listOf(ok, failed)))
        assertEquals(ToolStatusKind.Running, aggregateToolStatusKind(listOf(failed, running)))
        assertEquals(ToolStatusKind.Failed, aggregateToolStatusKind(listOf(cancelled)))
        assertEquals(ToolStatusKind.Failed, aggregateToolStatusKind(listOf(ok, cancelled)))
    }

    @Test
    fun groupedChildLabelDimmedOnlyPending() {
        assertFalse(groupedChildLabelDimmed(ToolStatusKind.Running))
        assertTrue(groupedChildLabelDimmed(ToolStatusKind.Pending))
        assertFalse(groupedChildLabelDimmed(ToolStatusKind.Succeeded))
        assertFalse(groupedChildLabelDimmed(ToolStatusKind.Failed))
    }

    @Test
    fun aggregateDurationPillSpanSumAndRunning() {
        fun tool(id: String, start: Long?, finish: Long?, running: Boolean = false) = ToolRun(
            id = id, name = "read", args = "{}", running = running, startedAt = start, finishedAt = finish,
        )
        // Span: max finished - min started.
        assertEquals(5_000L, aggregateDurationMs(listOf(tool("1", 1_000L, 3_000L), tool("2", 2_000L, 6_000L))))
        assertEquals("5s", aggregatePillLabel(listOf(tool("1", 1_000L, 3_000L), tool("2", 2_000L, 6_000L))))
        // Running tool ends at nowMs.
        assertEquals(4_000L, aggregateDurationMs(listOf(tool("1", 1_000L, 3_000L), tool("2", 2_000L, null, running = true)), nowMs = 5_000L))
        // Zero-length orphan row (createdAt == finishedAt) must not
        // inflate the wall-clock span.
        val orphan = ToolRun(
            id = "o", name = "bash", args = "{}", running = false,
            createdAt = 5_000L, finishedAt = 5_000L,
        )
        assertEquals(1_000L, aggregateDurationMs(listOf(tool("1", 1_000L, 2_000L), orphan)))
        // No countable timestamps.
        assertNull(aggregateDurationMs(listOf(tool("1", null, null), tool("2", 1_000L, null))))
        assertNull(aggregateDurationMs(emptyList()))
        assertTrue(aggregateElapsedTickEnabled(listOf(tool("1", 1_000L, null, running = true))))
        assertFalse(aggregateElapsedTickEnabled(listOf(tool("1", 1_000L, 2_000L))))
        // Single-tool pill includes failed tools.
        val failed = tool("f", 1_000L, 2_500L).copy(isError = true)
        assertEquals("1.5s", toolPillLabel(failed, nowMs = 9_999L))
        assertNull(toolPillLabel(tool("n", null, null), nowMs = 1_000L))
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
        assertEquals(100L, messagePromptTokens(tokensIn = 100L, cacheWrite = -25L))
        assertEquals(10L, messagePromptTokens(tokensIn = -5L, cacheWrite = 10L))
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

    // ---- grouped child label + realtime elapsed ----

    @Test
    fun groupedTodoChildLabelUsesFactsWhenCollapsedBlank() {
        fun todo(id: String, args: String, detailsJson: String) = buildToolPresentation(
            ToolRun(id = id, name = "todo", args = args, running = false, detailsJson = detailsJson),
        )
        val append = todo(
            "1",
            """{"op":"append","items":["x"]}""",
            """{"phases":[{"name":"P","tasks":[{"content":"x","status":"completed"},{"content":"y","status":"pending"}]}]}""",
        )
        val start = todo(
            "2",
            """{"op":"start","task":"x"}""",
            """{"phases":[{"name":"P","tasks":[{"content":"x","status":"pending"}]}]}""",
        )
        assertEquals("append | 1/2", groupedChildLabel("todo", append))
        assertEquals("start | 0/1", groupedChildLabel("todo", start))
        assertNotEquals(groupedChildLabel("todo", append), groupedChildLabel("todo", start))
        val read = buildToolPresentation(
            ToolRun(id = "3", name = "read", args = """{"path":"src/Foo.kt"}""", running = false),
        )
        assertEquals("src/Foo.kt", groupedChildLabel("read", read))
        val evalNoTitle = buildToolPresentation(
            ToolRun(id = "4", name = "eval", args = """{"language":"py","code":"x"}""", running = false),
        )
        assertEquals("py", groupedChildLabel("eval", evalNoTitle))
    }

    @Test
    fun runningElapsedLabelFormatsAndGatesTicker() {
        val running = ToolRun(id = "r", name = "bash", args = "{}", running = true, startedAt = 1_000L)
        assertTrue(runningElapsedTickEnabled(running))
        assertEquals("0ms", runningElapsedLabel(running, nowMs = 1_000L))
        assertEquals("500ms", runningElapsedLabel(running, nowMs = 1_500L))
        assertEquals("1s", runningElapsedLabel(running, nowMs = 2_000L))
        assertEquals("1.5s", runningElapsedLabel(running, nowMs = 2_500L))
        assertNull(runningElapsedLabel(running, nowMs = 500L))
        assertNull(runningElapsedLabel(running.copy(startedAt = null), nowMs = 2_500L))
        assertFalse(runningElapsedTickEnabled(running.copy(startedAt = null)))
        val createdOnly = running.copy(startedAt = null, createdAt = 1_000L)
        assertTrue(runningElapsedTickEnabled(createdOnly))
        assertEquals("1.5s", runningElapsedLabel(createdOnly, nowMs = 2_500L))
        val finished = running.copy(running = false, finishedAt = 3_500L)
        assertFalse(runningElapsedTickEnabled(finished))
        assertNull(runningElapsedLabel(finished, nowMs = 9_000L))
        assertEquals("2.5s", toolElapsedLabel(finished))
        assertEquals("3ms", toolElapsedLabel(finished.copy(finishedAt = 1_003L)))
    }

    // ---- turn digest live header ----

    @Test
    fun digestLiveHeaderShowsLastRunningToolName() {
        fun run(id: String, name: String, running: Boolean) =
            ToolRun(id = id, name = name, args = "{}", running = running)
        val live = summarizeTurnDigest(
            listOf(run("1", "read", false), run("2", "glob", true), run("3", "edit", true)),
        )
        assertTrue(live.isRunning)
        assertEquals("Edit", live.currentToolName)
        assertEquals(
            "Edit",
            turnDigestHeaderText(live, actionsLabel = "3 actions", filesChangedLabel = "1 file changed"),
        )
        val done = summarizeTurnDigest(listOf(run("1", "read", false), run("2", "glob", false)))
        assertFalse(done.isRunning)
        assertEquals("Glob", done.currentToolName)
    }

    @Test
    fun digestFinalHeaderCountsActionsAndChangedFilesOnly() {
        fun done(id: String, name: String, args: String = "{}") =
            ToolRun(id = id, name = name, args = args, running = false)
        val noFiles = summarizeTurnDigest(listOf(done("1", "read"), done("2", "bash")))
        assertEquals(2, noFiles.toolCount)
        assertTrue(noFiles.changedFiles.isEmpty())
        assertEquals("2 actions", turnDigestHeaderText(noFiles, actionsLabel = "2 actions", filesChangedLabel = null))
        val withFiles = summarizeTurnDigest(
            listOf(
                done("1", "edit", """{"path":"src/Foo.kt","oldText":"a","newText":"b"}"""),
                done("2", "read"),
            ),
        )
        assertEquals(listOf("src/Foo.kt"), withFiles.changedFiles)
        assertEquals(
            "2 actions | 1 file changed",
            turnDigestHeaderText(withFiles, actionsLabel = "2 actions", filesChangedLabel = "1 file changed"),
        )
    }

    @Test
    fun turnPillSuppressedWhileRunningAlwaysWhenSettled() {
        fun digest(running: Boolean, durationMs: Long?) = TurnDigest(
            toolCount = 1, durationMs = durationMs, readCount = 0, searchCount = 0,
            changedFiles = emptyList(), added = 0, removed = 0, bashSucceeded = 0,
            bashFailed = 0, codeSucceeded = 0, codeFailed = 0, errorsFixed = 0,
            isRunning = running,
        )
        assertNull(turnPillLabelOf(digest(running = true, durationMs = 5_000L)))
        assertEquals("5s", turnPillLabelOf(digest(running = false, durationMs = 5_000L)))
        assertNull(turnPillLabelOf(digest(running = false, durationMs = null)))
    }

    // ---- turn footer collapsed segments: cache always inline ----

    @Test
    fun footerCollapsedKeysAlwaysIncludeCacheWhenUsageKnown() {
        val base = ChatTurnSummary(
            hasAssistant = true, tokensIn = 100L, tokensOut = 50L, cacheRead = null, cacheWrite = 25L,
        )
        assertEquals(listOf("in", "out", "cache"), turnFooterCollapsedSegmentKeys(base))
        assertEquals(listOf("in", "out", "cache"), turnFooterCollapsedSegmentKeys(base.copy(cacheRead = 0L)))
        assertEquals(listOf("in", "out", "cache"), turnFooterCollapsedSegmentKeys(base.copy(cacheRead = 2_048L)))
        // No usage known -> no token segments.
        assertEquals(emptyList<String>(), turnFooterCollapsedSegmentKeys(base.copy(tokensIn = null)))
        assertEquals(emptyList<String>(), turnFooterCollapsedSegmentKeys(base.copy(hasAssistant = false)))
    }

    @Test
    fun footerDetailKeysExcludeCacheNoDuplication() {
        val summary = ChatTurnSummary(
            hasAssistant = true,
            tokensIn = 100L,
            tokensOut = 50L,
            cacheRead = 2_048L,
            requestDurationMs = 2_000L,
            cost = 0.5,
            premiumRequests = 3L,
        )
        val collapsed = turnFooterCollapsedSegmentKeys(summary)
        val detail = turnFooterDetailSegmentKeys(summary)
        assertTrue("rate" in collapsed)
        assertFalse("rate" in detail)
        assertEquals(listOf("cost", "premium"), detail)
        assertFalse("cache" in detail)
        assertEquals(1, collapsed.count { it == "cache" })
        assertTrue(collapsed.intersect(detail.toSet()).isEmpty())
    }


    // ---- unified block pure logic ----

    @Test
    fun todoHeaderProgressCountsBlockedInDenominatorOnly() {
        val counts = TodoCounts(active = 0, upcoming = 0, done = 9, inProgress = 0, blocked = 1, total = 10)
        assertEquals("9/10", todoHeaderProgress(counts))
        assertEquals("1 blocked", todoBlockedLabel(counts))
        val withCurrent = TodoCounts(active = 1, upcoming = 3, done = 2, inProgress = 1, blocked = 1, total = 7)
        assertEquals("3/7", todoHeaderProgress(withCurrent))
        assertEquals("1 blocked", todoBlockedLabel(withCurrent))
        val noBlocked = TodoCounts(active = 0, upcoming = 1, done = 1, inProgress = 0, blocked = 0, total = 2)
        assertNull(todoBlockedLabel(noBlocked))
        assertNull(todoHeaderProgress(null))
    }

    @Test
    fun todoCountsFromPhasesSplitsBlocked() {
        val details = """{"phases":[{"name":"P","tasks":""" +
            """[{"content":"a","status":"completed"},{"content":"b","status":"blocked"},""" +
            """{"content":"c","status":"in_progress"}]}]}"""
        val counts = todoCountsOf(details, bodyText = "", beforeDoneTitles = emptySet())
        assertEquals(TodoCounts(active = 1, upcoming = 0, done = 1, inProgress = 1, blocked = 1, total = 3), counts)
        assertEquals("2/3", todoHeaderProgress(counts))
    }

    @Test
    fun readTargetFormattingJoinsRangesWithoutSpaces() {
        assertEquals("src/A.kt:130-150,200-210", formatReadTarget("src/A.kt", listOf(130..150, 200..210)))
        assertEquals("src/A.kt", formatReadTarget("src/A.kt"))
        assertEquals("src/A.kt:5", formatReadTarget("src/A.kt", listOf(5..5)))
        assertEquals("", formatReadTarget("  "))
    }

    @Test
    fun readTargetsPreferDisplayTargetsThenArgsFiles() {
        val withDetails = ToolRun(
            id = "r1", name = "read", args = """{"path":"src/X.kt"}""", running = false,
            detailsJson = """{"displayReadTargets":[{"path":"src/A.kt","ranges":[130,150]}]}""",
        )
        assertEquals(
            listOf("src/A.kt:130-150"),
            readTargetsOf(withDetails, parseToolArgsForTest(withDetails.args), fallbackLine = "src/X.kt"),
        )
        val withRange = ToolRun(
            id = "r2", name = "read", args = """{"path":"src/X.kt"}""", running = false,
            detailsJson = """{"displayReadTargets":[{"path":"src/A.kt","ranges":[[130,150],[200,210]]}]}""",
        )
        assertEquals(
            listOf("src/A.kt:130-150,200-210"),
            readTargetsOf(withRange, parseToolArgsForTest(withRange.args), fallbackLine = "src/X.kt"),
        )
        val p = buildToolPresentation(
            ToolRun(id = "r3", name = "read", args = """{"files":["a.kt","b.kt"]}""", running = false, output = "x"),
        )
        assertEquals(listOf("a.kt", "b.kt"), p.readTargets)
    }

    @Test
    fun startTruncatePathKeepsTailFilename() {
        assertEquals("short.kt", startTruncatePath("short.kt", maxChars = 20))
        assertEquals("…/ong-filename.kt", startTruncatePath("a/very/long/ong-filename.kt", maxChars = 17))
        assertEquals("…", startTruncatePath("abc.kt", maxChars = 1))
        assertEquals("abc.kt", startTruncatePath("abc.kt", maxChars = 0))
    }

    @Test
    fun editFilesParsePerFileResultsAndOutputSections() {
        val perFile = buildToolPresentation(
            ToolRun(
                id = "e1", name = "ast_edit", args = """{"paths":["src/A.kt"]}""", running = false,
                detailsJson = """{"perFileResults":[{"path":"src/A.kt","diff":"-1|old\n+1|new\n+2|newer"},{"path":"src/B.kt","insertions":3,"deletions":1}]}""",
            ),
        )
        assertEquals(listOf("src/A.kt", "src/B.kt"), perFile.editFiles.map { it.path })
        assertEquals(DiffStats(2, 1), perFile.editFiles[0].stats)
        assertEquals(DiffStats(3, 1), perFile.editFiles[1].stats)
        val fromOutput = buildToolPresentation(
            ToolRun(
                id = "e2", name = "ast_edit", args = """{"paths":["src/A.kt","src/B.kt"]}""", running = false,
                output = "src/A.kt (1 replacement):\n-1:a\n+1:b\nsrc/B.kt (1 replacement):\n-2:c\n+2:d\n+3:e",
            ),
        )
        assertEquals(listOf("src/A.kt", "src/B.kt"), fromOutput.editFiles.map { it.path })
        assertEquals(DiffStats(1, 1), fromOutput.editFiles[0].stats)
        assertEquals(DiffStats(2, 1), fromOutput.editFiles[1].stats)
    }

    @Test
    fun askAnswersFormatNumberedWithoutLabel() {
        assertEquals(listOf("1. one", "2. two"), formatAskAnswers(listOf(" one ", "", "two")))
        val tool = ToolRun(
            id = "a1", name = "ask", args = "{}", running = false,
            output = "User answers:\nfirst\n\nsecond",
            detailsJson = """{"answers":["first","second"]}""",
        )
        assertEquals(listOf("1. first", "2. second"), askAnswersOf(tool))
        val cancelled = tool.copy(isError = true, errorCode = "cancelled")
        assertEquals(emptyList<String>(), askAnswersOf(cancelled))
    }

    @Test
    fun askAnswersParseBackendStructuredShapeById() {
        // Real engine shape: answers {id, selected_options, custom_input}
        // paired with questions by id, in question order (not arrival).
        val tool = ToolRun(
            id = "a2", name = "ask", args = "{}", running = false,
            output = "User answers:\nq2: \"free text\"\nq1: [A, B]",
            detailsJson = """{"questions":[{"id":"q1","question":"Pick?","multi":true},{"id":"q2","question":"Other?"}],""" +
                """"answers":[{"id":"q2","custom_input":"free text"},{"id":"q1","selected_options":["A","B"]}]}""",
        )
        assertEquals(listOf("1. A, B", "2. ✓ Custom answer: free text"), askAnswersOf(tool))
        // Both ready options and a custom input: ready first, then the
        // custom line, inside the one numbered entry.
        val both = tool.copy(
            detailsJson = """{"questions":[{"id":"q1","question":"Pick?","multi":true}],""" +
                """"answers":[{"id":"q1","selected_options":["A","B"],"custom_input":"mine"}]}""",
        )
        assertEquals(listOf("1. A, B\n✓ Custom answer: mine"), askAnswersOf(both))
        // Freeform fallback only: pre-numbered lines are not renumbered.
        val freeform = tool.copy(detailsJson = "")
        assertEquals(listOf("1. q2: \"free text\"", "2. q1: [A, B]"), askAnswersOf(freeform))
    }

    @Test
    fun editFilesSplitOverallDiffForPathOnlyDetails() {
        // Path-only details.files must split the overall per-file diff
        // instead of repeating it whole on every row; the `\n\n`
        // block separator is dropped, never kept as a trailing blank
        // context row of the non-final segment.
        val p = buildToolPresentation(
            ToolRun(
                id = "e3", name = "ast_edit", args = """{}""", running = false,
                detailsJson = """{"files":["src/A.kt","src/B.kt"],"diff":"src/A.kt\n-1|old\n+1|new\n\nsrc/B.kt\n-2|gone\n+2|fresh\n+3|extra"}""",
            ),
        )
        assertEquals(listOf("src/A.kt", "src/B.kt"), p.editFiles.map { it.path })
        assertEquals(DiffStats(1, 1), p.editFiles[0].stats)
        assertEquals(DiffStats(2, 1), p.editFiles[1].stats)
        assertEquals(2, p.editFiles[0].diffLines?.size)
        assertEquals(3, p.editFiles[1].diffLines?.size)
    }

    @Test
    fun thinkingPreviewIsFirstNonBlankLineOfFirstPart() {
        assertEquals("hello world", thinkingPreviewLine(listOf("\n  hello world  \nsecond", "third")))
        assertEquals("", thinkingPreviewLine(listOf("   ", "later")))
        assertEquals("", thinkingPreviewLine(emptyList()))
    }

    @Test
    fun containerTextsUseFullCommandFirstLineAndExpandedVerbatim() {
        val bash = buildToolPresentation(
            ToolRun(id = "b1", name = "bash", args = """{"command":"ls  -la\n&& echo hi"}""", running = false),
        )
        assertEquals("ls  -la", collapsedContainerText("bash", bash))
        assertEquals("ls  -la\n&& echo hi", expandedInputText("bash", bash))
        val grep = buildToolPresentation(
            ToolRun(id = "g1", name = "grep", args = """{"pattern":"foo","path":"src"}""", running = false),
        )
        assertEquals("foo in src", collapsedContainerText("grep", grep))
        val eval = buildToolPresentation(
            ToolRun(id = "e1", name = "eval", args = """{"code":"echo hi\nsecond"}""", running = false),
        )
        assertEquals("echo hi", collapsedContainerText("eval", eval))
        assertEquals("echo hi\nsecond", expandedInputText("eval", eval))
        // Uppercase resolves through registry lowercasing.
        assertEquals("ls  -la", collapsedContainerText("BASH", bash))
        assertEquals("echo hi", collapsedContainerText("EVAL", eval))
        assertEquals("echo hi\nsecond", expandedInputText("EVAL", eval))
        // Unknown tools take the fallback spec (commandMode None):
        // fullCommand is never treated as a command container.
        val manual = ToolPresentation(
            header = "", inputText = "", outputText = "", diffLines = null,
            primaryText = "", collapsedInput = "fallback-line", argsText = "",
            targetLine = "target-line", fullCommand = "ls -la\n&& echo hi",
        )
        assertEquals("fallback-line", collapsedContainerText("custom_tool", manual))
        assertEquals("target-line", expandedInputText("custom_tool", manual))
        assertEquals("ls -la", collapsedContainerText("shell", manual))
    }

    private fun parseToolArgsForTest(raw: String): Map<String, JsonValue>? = parseToolJsonObject(raw)?.entries
}
