package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assert.assertNull
import org.junit.Test

class ChatToolCardsTurnDigestTest {

    private fun tool(
        id: String = "t1",
        name: String,
        args: String = "{}",
        output: String = "",
        running: Boolean = false,
        isError: Boolean = false,
        detailsJson: String = "",
        errorCode: String = "",
        startedAt: Long? = null,
        finishedAt: Long? = null,
        durationMs: Long? = null,
    ): ToolRun = ToolRun(
        id = id,
        name = name,
        args = args,
        output = output,
        running = running,
        isError = isError,
        detailsJson = detailsJson,
        errorCode = errorCode,
        startedAt = startedAt,
        finishedAt = finishedAt,
        durationMs = durationMs,
    )

    // ---- xd://resolve / xd://reject identity + presentation ----

    @Test
    fun xdIdentityForms() {
        val byName = toolIdentity("xd://resolve")
        assertEquals("write", byName.canonicalName)
        assertEquals(XdDevice.Resolve, byName.xdDevice)
        assertEquals("resolve", byName.normalizedName)
        assertEquals("write", toolIdentity("XD://RESOLVE").canonicalName)

        val rejectByPath = toolIdentity(
            "write",
            parseToolArgs("""{"path":"xd://reject","content":"no"}"""),
        )
        assertEquals("write", rejectByPath.canonicalName)
        assertEquals(XdDevice.Reject, rejectByPath.xdDevice)

        val plainWrite = toolIdentity("write", parseToolArgs("""{"path":"src/Foo.kt","content":"hi"}"""))
        assertEquals("write", plainWrite.canonicalName)
        assertNull(plainWrite.xdDevice)

        val patchResolve = toolIdentity(
            "write",
            parseToolArgs("""{"path":"xd://resolve","patch":"*** Update File: a.kt"}"""),
        )
        assertEquals("apply_patch", patchResolve.canonicalName)
        assertEquals(XdDevice.Resolve, patchResolve.xdDevice)

        // Non-device xd names keep the full name (generic fallback).
        val custom = toolIdentity("xd://x/ast_edit")
        assertEquals("xd://x/ast_edit", custom.canonicalName)
        assertEquals("ast_edit", custom.normalizedName)
        assertNull(custom.xdDevice)

        assertEquals(XdDevice.Reject, xdDeviceOfPath(" xd://Reject "))
        assertNull(xdDeviceOfPath("xd://x/resolve"))
        assertNull(xdDeviceOfPath("src/Foo.kt"))
        assertNull(xdDeviceOfPath(null))
    }

    @Test
    fun xdWriteResolveRendersCleanStatusCard() {
        val p = buildToolPresentation(
            tool(
                name = "write",
                args = """{"path":"xd://resolve","content":"looks good"}""",
                output = "Applied: AST Edit: 1 replacement in 1 file. Reason: looks good",
                detailsJson = """{"applied":["src/main.rs"],"failed":[],"diff":"src/main.rs\n-1|old\n+1|new"}""",
            ),
        )
        assertEquals("write", p.canonicalToolName)
        assertEquals(XdDevice.Resolve, p.xdDevice)
        assertEquals("Apply AST", p.headerName)
        assertEquals("src/main.rs", p.collapsedInput)
        assertEquals("src/main.rs", p.targetLine)
        assertFalse(p.header.contains("xd://"))
        assertFalse(p.collapsedInput.contains("xd://"))
        assertFalse(p.targetLine.contains("xd://"))
        // No raw reason-args dump in the expanded payload slot.
        assertEquals("", p.argsText)
        assertTrue(p.header.contains("src/main.rs"))
        assertTrue(p.detailsFacts.none { it.contains("applied") || it.contains("rejected") })
        assertNotNull(p.diffLines)
        assertTrue(p.diffLines.orEmpty().any { it.kind == DiffKind.Added })
    }

    @Test
    fun xdWriteResolveWithPatchArgsGetsApplyPatchSemantics() {
        val p = buildToolPresentation(
            tool(
                name = "write",
                args = """{"path":"xd://resolve","patch":"*** Update File: src/Foo.kt\n@@ -1,1 +1,1 @@\n-old\n+new"}""",
                output = "",
            ),
        )
        assertEquals("apply_patch", p.canonicalToolName)
        assertEquals(XdDevice.Resolve, p.xdDevice)
        assertEquals("src/Foo.kt", p.collapsedInput)
        assertEquals("Apply AST", p.headerName)
        assertFalse(p.header.contains("xd://"))
        assertTrue(p.header.startsWith("Apply AST src/Foo.kt"))
        assertNotNull(p.diffLines)
        assertTrue(p.diffLines.orEmpty().any { it.kind == DiffKind.Added })
        assertTrue(p.diffLines.orEmpty().any { it.kind == DiffKind.Removed })
    }

    @Test
    fun xdWriteRejectRendersRejectedStatus() {
        val p = buildToolPresentation(
            tool(
                name = "write",
                args = """{"path":"xd://reject","content":"wrong callsites"}""",
                output = "Discarded: AST Edit: 1 replacement in 1 file. Reason: wrong callsites",
                detailsJson = """{"discarded":true,"label":"AST Edit: 1 replacement in 1 file"}""",
            ),
        )
        assertEquals("write", p.canonicalToolName)
        assertEquals(XdDevice.Reject, p.xdDevice)
        assertEquals("Discard AST", p.headerName)
        assertEquals("", p.collapsedInput)
        assertEquals("Discard AST", p.header)
        assertEquals("", p.argsText)
        assertFalse(p.header.contains("xd://"))
        assertFalse(p.collapsedInput.contains("xd://"))
        assertEquals("", p.primaryText)
    }

    @Test
    fun xdDetailsFactsReadNestedResolveShapes() {
        val nested = """{"xdev":{"inner":{"action":"apply","sourceToolName":"ast_edit","sourceResultDetails":{"applied":["a.kt","b.kt"],"failed":["c.kt: stale"]}}}}"""
        val facts = detailsFactsOf("xd://resolve", nested)
        assertFalse(facts.any { it.contains("applied") })
        assertTrue(facts.contains("failed 1"))
        assertEquals(listOf("a.kt", "b.kt"), xdAppliedTargetsOf(nested))

        val byWritePath = detailsFactsOf(
            "write",
            """{"applied":["x.kt"]}""",
            args = parseToolArgs("""{"path":"xd://resolve","content":"go"}"""),
        )
        assertEquals(emptyList<String>(), byWritePath)
    }

    // ---- bash/shell/eval details-derived failure ----

    @Test
    fun bashDetailsFailureMarksFailedEvenWhenNotError() {
        val exit = tool(name = "bash", args = """{"command":"make check"}""", detailsJson = """{"exitCode":3}""")
        assertTrue(detailsFailureOf("bash", exit.detailsJson))
        assertTrue(toolDetailsFailed(exit))
        assertEquals(ToolStatusKind.Failed, toolStatusKind(exit))
        assertTrue(buildToolPresentation(exit).detailsFailed)

        assertTrue(detailsFailureOf("bash", """{"exitCode":0,"timedOut":true}"""))
        assertTrue(detailsFailureOf("bash", """{"cancelled":true}"""))
        assertTrue(toolDetailsFailed(tool(name = "shell", detailsJson = """{"exit_code":"2"}""")))
        assertTrue(detailsFailureOf("eval", """{"exit_code":1}"""))

        val ok = tool(name = "bash", detailsJson = """{"exitCode":0}""")
        assertFalse(detailsFailureOf("bash", ok.detailsJson))
        assertEquals(ToolStatusKind.Succeeded, toolStatusKind(ok))
        assertFalse(buildToolPresentation(ok).detailsFailed)
        assertEquals(ToolStatusKind.Failed, aggregateToolStatusKind(listOf(ok, exit)))

        // Gate matches the facts projection: non-shell/eval tools and
        // malformed details never gain a details failure.
        assertFalse(detailsFailureOf("read", """{"exitCode":9}"""))
        assertFalse(detailsFailureOf("custom_tool", """{"cancelled":true}"""))
        assertFalse(detailsFailureOf("bash", """{"exitCode":"""))
        assertFalse(detailsFailureOf("bash", ""))
    }

    @Test
    fun cancelledAskBenignSkipSemanticsStayIntact() {
        val ask = tool(
            name = "ask",
            args = """{"questions":[{"question":"Ship?","options":["yes"]}]}""",
            isError = true,
            errorCode = "cancelled",
            detailsJson = """{"cancelled":true}""",
        )
        // No details failure is derived for ask (gate), and the
        // logic-only benign-skip predicate is unchanged.
        assertFalse(detailsFailureOf("ask", ask.detailsJson))
        assertTrue(ask.isBenignSkip())
        // Presentation semantics unchanged: an error still reads failed.
        assertEquals(ToolStatusKind.Failed, toolStatusKind(ask))

        // Cancelled bash: benign skip still excludes it from digest
        // buckets when it is an error; details-only cancellation
        // (isError=false) counts as a bash failure.
        val cancelledBashError = tool(
            id = "b1",
            name = "bash",
            isError = true,
            errorCode = "cancelled",
            detailsJson = """{"cancelled":true}""",
        )
        assertTrue(cancelledBashError.isBenignSkip())
        val suppressed = summarizeTurnDigest(listOf(cancelledBashError))
        assertEquals(0, suppressed.bashFailed)
        assertEquals(0, suppressed.bashSucceeded)

        val cancelledBashDetailsOnly = cancelledBashError.copy(isError = false, errorCode = "")
        val counted = summarizeTurnDigest(listOf(cancelledBashDetailsOnly))
        assertEquals(1, counted.bashFailed)
        assertEquals(0, counted.bashSucceeded)
    }

    @Test
    fun digestCountsDetailsFailedShellAndEval() {
        val digest = summarizeTurnDigest(
            listOf(
                tool(id = "1", name = "bash", detailsJson = """{"exitCode":1}"""),
                tool(id = "2", name = "bash", detailsJson = """{"exitCode":0}"""),
                tool(id = "3", name = "eval", detailsJson = """{"timedOut":true}"""),
                tool(id = "4", name = "eval", detailsJson = """{"exitCode":0}"""),
            ),
        )
        assertEquals(1, digest.bashFailed)
        assertEquals(1, digest.bashSucceeded)
        assertEquals(1, digest.codeFailed)
        assertEquals(1, digest.codeSucceeded)
    }

    // ---- Denied vs Cancelled vs Failed ----

    @Test
    fun deniedOutcomeIsNeitherBenignSkipNorDigestFailure() {
        val denied = tool(
            id = "d1",
            name = "bash",
            args = """{"command":"git push --force"}""",
            output = "Denied: force push to main is blocked by policy",
            isError = true,
            errorCode = "Denied",
        )
        val cancelled = denied.copy(id = "c1", errorCode = "Cancelled", output = "cancelled")
        val failed = denied.copy(id = "f1", errorCode = "CommandFailed", output = "exit 1")

        // Wire "Denied" is not a benign skip; only errors carry it.
        assertTrue(denied.isDenied())
        assertFalse(denied.isBenignSkip())
        assertFalse(denied.copy(isError = false).isDenied())
        assertTrue(cancelled.isBenignSkip())
        assertFalse(cancelled.isDenied())
        assertFalse(failed.isDenied())
        assertFalse(failed.isBenignSkip())

        val digest = summarizeTurnDigest(listOf(denied, cancelled, failed))
        assertEquals(1, digest.bashFailed)
        assertEquals(0, digest.bashSucceeded)
        assertEquals(0, digest.errorsFixed)
        assertEquals(emptySet<String>(), digest.fixedErrorIds)

        // Denied never queues a failure that a later success could fix.
        val deniedThenSuccess = summarizeTurnDigest(
            listOf(
                denied,
                denied.copy(id = "ok", isError = false, errorCode = "", output = "ok"),
            ),
        )
        assertEquals(0, deniedThenSuccess.errorsFixed)
        assertEquals(emptySet<String>(), deniedThenSuccess.fixedErrorIds)
        assertEquals(1, deniedThenSuccess.bashSucceeded)

        // Denied never fixes an already queued failure on the same target.
        val failedThenDenied = summarizeTurnDigest(listOf(failed, denied))
        assertEquals(0, failedThenDenied.errorsFixed)
        assertEquals(emptySet<String>(), failedThenDenied.fixedErrorIds)
    }

    @Test
    fun deniedEvalAndDigestHeaderExcludeDeniedFromFailures() {
        val deniedEval = tool(
            id = "e1",
            name = "eval",
            args = """{"code":"print(1)"}""",
            isError = true,
            errorCode = "Denied",
        )
        val digest = summarizeTurnDigest(listOf(deniedEval))
        assertEquals(0, digest.codeFailed)
        assertEquals(0, digest.codeSucceeded)
        assertEquals(0, digest.errorsFixed)
        assertNull(digestFailedCountLabel(listOf(deniedEval)))
        val failed = deniedEval.copy(id = "e2", errorCode = "CommandFailed")
        assertEquals("×1", digestFailedCountLabel(listOf(deniedEval, failed)))
    }

    @Test
    fun deniedCardStatusIsDistinctMonochromeAndKeepsReason() {
        val denied = tool(
            id = "d1",
            name = "ask",
            args = """{"questions":[{"question":"Ship?"}]}""",
            output = "Denied: approval blocked by policy",
            isError = true,
            errorCode = "Denied",
        )
        val cancelled = denied.copy(id = "c1", errorCode = "Cancelled", output = "cancelled")
        val failed = denied.copy(id = "f1", errorCode = "CommandFailed", output = "boom")
        val succeeded = denied.copy(id = "s1", isError = false, errorCode = "", output = "ok")

        assertEquals(ToolStatusKind.Denied, toolStatusKind(denied))
        assertEquals(ToolStatusKind.Failed, toolStatusKind(cancelled))
        assertEquals(ToolStatusKind.Failed, toolStatusKind(failed))
        assertEquals(ToolStatusKind.Succeeded, toolStatusKind(succeeded))
        assertEquals(ToolStatusKind.Denied, aggregateToolStatusKind(listOf(denied)))
        assertEquals(ToolStatusKind.Denied, aggregateToolStatusKind(listOf(denied, succeeded)))
        assertEquals(ToolStatusKind.Failed, aggregateToolStatusKind(listOf(denied, failed)))

        // The refusal reason survives: a Denied ask is not cancelled.
        assertFalse(isAskBodyCancelled(denied))
        assertTrue(isAskBodyCancelled(cancelled))
        assertEquals("Denied", TOOL_DENIED_STATUS_LABEL)
        val bashDenied = denied.copy(
            id = "d2",
            name = "bash",
            args = """{"command":"git push --force"}""",
            detailsJson = "",
        )
        assertEquals("Denied: approval blocked by policy", buildToolPresentation(bashDenied).primaryText)
    }

    @Test
    fun digestDetailsFailureCanBeFixedBySameTargetSuccess() {
        val args = """{"command":"make check"}"""
        val digest = summarizeTurnDigest(
            listOf(
                tool(id = "1", name = "bash", args = args, detailsJson = """{"exitCode":2}"""),
                tool(id = "2", name = "bash", args = args, detailsJson = """{"exitCode":0}"""),
            ),
        )
        assertEquals(setOf("1"), digest.fixedErrorIds)
        assertEquals(1, digest.errorsFixed)
    }

    // ---- 1 -> 2+ digest auto-expand helpers ----

    @Test
    fun digestChildExpansionHelpersSimulateOneToTwoTransition() {
        // Single-tool phase: the only card reports itself open.
        var openChildIds = openChildIdsAfter(emptySet(), "t1", open = true)
        assertEquals(setOf("t1"), openChildIds)
        // Second tool arrives: the digest initial state (evaluated
        // when the multi branch first composes) starts expanded.
        assertTrue(digestInitialExpanded(openChildIds))
        assertTrue(digestExpandedAfterChildChange(currentExpanded = false, openChildIds = openChildIds))

        // A freshly composed sibling reporting itself closed does
        // not evict the previously open first tool.
        openChildIds = openChildIdsAfter(openChildIds, "t2", open = false)
        assertEquals(setOf("t1"), openChildIds)

        // Closing the last open child clears the set but never
        // collapses an already-expanded digest by itself.
        openChildIds = openChildIdsAfter(openChildIds, "t1", open = false)
        assertEquals(emptySet<String>(), openChildIds)
        assertFalse(digestInitialExpanded(openChildIds))
        assertTrue(digestExpandedAfterChildChange(currentExpanded = true, openChildIds = openChildIds))
        assertFalse(digestExpandedAfterChildChange(currentExpanded = false, openChildIds = openChildIds))
    }

    // ---- multi-file diff rows default expanded ----

    @Test
    fun editFileRowsDefaultExpandedAndToggleIndividually() {
        // Empty collapsed set (initial state): every row expanded,
        // staged files included.
        val collapsed = emptySet<String>()
        assertTrue(editFileExpanded("src/A.kt", collapsed))
        assertTrue(editFileExpanded("src/B.kt", collapsed))

        // Collapse one row; siblings stay expanded.
        val afterCollapseA = collapsedEditFilesAfter(collapsed, "src/A.kt", expanded = false)
        assertEquals(setOf("src/A.kt"), afterCollapseA)
        assertFalse(editFileExpanded("src/A.kt", afterCollapseA))
        assertTrue(editFileExpanded("src/B.kt", afterCollapseA))

        // Re-expand it; the set returns to all-expanded.
        assertEquals(collapsed, collapsedEditFilesAfter(afterCollapseA, "src/A.kt", expanded = true))
    }

    // ---- diff ellipsis + grep meta helpers ----

    @Test
    fun ellipsisRowIsAlignedAndCarriesNoNumber() {
        assertTrue(isDiffEllipsisRow(DiffLine("…", DiffKind.Context, null)))
        assertFalse(isDiffEllipsisRow(DiffLine("…", DiffKind.Context, "3")))
        assertFalse(isDiffEllipsisRow(DiffLine("…", DiffKind.Added, null)))
        assertFalse(isDiffEllipsisRow(DiffLine("x", DiffKind.Context, null)))

        val lines = listOf(
            DiffLine("@@ -1,2 +1,2 @@", DiffKind.Context),
            DiffLine("a", DiffKind.Context),
            DiffLine("…", DiffKind.Context),
            DiffLine("b", DiffKind.Context),
        )
        // The ellipsis row neither numbers nor advances the counters.
        assertEquals(listOf(null, "1", null, "2"), diffLineNumbers(lines))
    }

    @Test
    fun grepMetaLineMatchesAfterIndent() {
        assertTrue(isGrepMetaLine("  meta: kind=structural"))
        assertTrue(isGrepMetaLine("meta: kind=structural"))
        assertFalse(isGrepMetaLine("  x meta: not leading"))
        assertFalse(isGrepMetaLine("src/Foo.kt:12: hit"))
    }

    // ---- digest duration: explicit durations only, never spans ----

    @Test
    fun digestDurationUsesParamThenSettledSumNeverSpan() {
        val spanOnly = summarizeTurnDigest(
            listOf(
                tool(id = "1", name = "read", startedAt = 1_000L, finishedAt = 9_000L),
                tool(id = "2", name = "bash", startedAt = 2_000L, finishedAt = 3_000L),
            ),
        )
        assertNull(spanOnly.durationMs)
        assertNull(turnPillLabelOf(spanOnly))
        val summed = summarizeTurnDigest(
            listOf(
                tool(id = "1", name = "read", startedAt = 1_000L, finishedAt = 9_000L, durationMs = 2_000L),
                tool(id = "2", name = "bash", durationMs = 3_000L),
                tool(id = "3", name = "bash", running = true, durationMs = 9_999L),
            ),
        )
        assertTrue(summed.isRunning)
        assertEquals(5_000L, summed.durationMs)
        // Running turns suppress the turn pill even with a duration.
        assertNull(turnPillLabelOf(summed))
        val settled = summarizeTurnDigest(
            listOf(tool(id = "1", name = "read", durationMs = 2_000L)),
        )
        assertEquals("2s", turnPillLabelOf(settled))
        val withParam = summarizeTurnDigest(
            listOf(tool(id = "1", name = "read", durationMs = 2_000L)),
            durationMs = 7_500L,
        )
        assertEquals(7_500L, withParam.durationMs)
        assertEquals("7.5s", turnPillLabelOf(withParam))
    }

    @Test
    fun digestTimePillUsesLiveAggregateWhileRunningAndSettledSumAfter() {
        val settledTools = listOf(
            tool(id = "1", name = "read", durationMs = 2_000L),
            tool(id = "2", name = "bash", durationMs = 3_000L),
        )
        val settled = summarizeTurnDigest(settledTools)
        assertEquals("5s", digestTimePillLabel(settledTools, settled, nowMs = null))

        val runningTools = settledTools + tool(
            id = "3",
            name = "bash",
            running = true,
            startedAt = 10_000L,
        )
        val running = summarizeTurnDigest(runningTools)
        assertTrue(running.isRunning)
        // Ticker at 13s: settled 5s + running elapsed 3s.
        assertEquals("8s", digestTimePillLabel(runningTools, running, nowMs = 13_000L))

        val noDurationTools = listOf(tool(id = "1", name = "read", startedAt = 1_000L, finishedAt = 9_000L))
        val noDuration = summarizeTurnDigest(noDurationTools)
        assertNull(digestTimePillLabel(noDurationTools, noDuration, nowMs = null))
    }

    // ---- slice 3.1: semantic summary, error badge, inline errors ----

    @Test
    fun digestGroupEntriesGroupMixedCallsByCategory() {
        val digest = summarizeTurnDigest(
            listOf(
                tool(id = "1", name = "bash", args = """{"command":"ls"}"""),
                tool(id = "2", name = "read", args = """{"path":"a.kt"}"""),
                tool(id = "3", name = "edit", args = """{"path":"b.kt","oldText":"x","newText":"y"}"""),
                tool(id = "4", name = "grep", args = """{"pattern":"TODO"}""", output = "a.kt:1: TODO"),
                tool(id = "5", name = "todo", args = """{"op":"view"}"""),
            ),
        )
        assertEquals(
            listOf(
                DigestGroupEntry(DigestGroupKind.Explored, 2),
                DigestGroupEntry(DigestGroupKind.Ran, 1),
                DigestGroupEntry(DigestGroupKind.Edited, 1),
                DigestGroupEntry(DigestGroupKind.Todo, 1),
            ),
            digestGroupEntries(digest),
        )
    }

    @Test
    fun digestGroupOverflowCountsHiddenCallsNotCategories() {
        val runs = mutableListOf<ToolRun>()
        repeat(2) { i -> runs += tool(id = "b$i", name = "bash", args = """{"command":"ls"}""") }
        runs += tool(id = "r", name = "read", args = """{"path":"a.kt"}""")
        repeat(5) { i ->
            runs += tool(id = "g$i", name = "grep", args = """{"pattern":"TODO"}""", output = "a.kt:1: TODO")
        }
        repeat(3) { i -> runs += tool(id = "t$i", name = "todo", args = """{"op":"view"}""") }
        val entries = digestGroupEntries(summarizeTurnDigest(runs))
        assertEquals(
            listOf(
                DigestGroupEntry(DigestGroupKind.Explored, 6),
                DigestGroupEntry(DigestGroupKind.Ran, 2),
                DigestGroupEntry(DigestGroupKind.Todo, 3),
            ),
            entries,
        )
        val selection = selectDigestGroups(
            entries = entries,
            availableWidthPx = 200,
            labelWidthPx = { 80 },
            separatorWidthPx = 10,
            overflowWidthPx = { ops -> 20 + ops },
        )
        assertEquals(listOf(DigestGroupEntry(DigestGroupKind.Explored, 6)), selection.visible)
        // Hidden Ran(2) + Todo(3) = 5 hidden calls, not 2 categories.
        assertEquals(5, selection.overflowOps)
    }

    @Test
    fun digestGroupEntriesCountDistinctEditedFiles() {
        val runs = listOf(
            tool(id = "1", name = "edit", args = """{"path":"b.kt","oldText":"x","newText":"y"}"""),
            tool(id = "2", name = "edit", args = """{"path":"b.kt","oldText":"p","newText":"q"}"""),
            tool(id = "3", name = "edit", args = """{"path":"c.kt","oldText":"m","newText":"n"}"""),
        )
        val entries = digestGroupEntries(summarizeTurnDigest(runs))
        // Count is distinct files (2); ops is invocations (3 edits),
        // which is what a hidden Edited group must add to the fold.
        assertEquals(
            listOf(DigestGroupEntry(DigestGroupKind.Edited, count = 2, ops = 3)),
            entries,
        )
    }

    @Test
    fun digestGroupOverflowCountsHiddenEditCallsNotFiles() {
        val selection = selectDigestGroups(
            entries = listOf(
                DigestGroupEntry(DigestGroupKind.Explored, 1),
                DigestGroupEntry(DigestGroupKind.Ran, 1),
                DigestGroupEntry(DigestGroupKind.Edited, 1, ops = 5),
            ),
            availableWidthPx = 150,
            labelWidthPx = { 60 },
            separatorWidthPx = 5,
            overflowWidthPx = { ops -> 10 + ops },
        )
        assertEquals(5, selection.overflowOps)
    }

    @Test
    fun digestErrorBadgeCountsOnlyRealFailures() {
        val denied = tool(id = "d", name = "bash", isError = true, errorCode = "Denied")
        val cancelled = tool(id = "c", name = "bash", isError = true, errorCode = "Cancelled")
        val failed = tool(id = "f", name = "bash", isError = true, errorCode = "CommandFailed")
        val ok = tool(id = "o", name = "bash")
        assertNull(digestFailedCountLabel(listOf(denied, cancelled, ok)))
        assertEquals("×1", digestFailedCountLabel(listOf(denied, cancelled, failed)))
        assertEquals("×2", digestFailedCountLabel(listOf(failed, failed.copy(id = "f2"))))
    }

    @Test
    fun digestGroupBadgeCountersTrackFailedWarningSkipped() {
        val readSettled = tool(
            id = "r1",
            name = "read",
            args = """{"path":"a.kt"}""",
            detailsJson = """{"warnings":["w1","w2"],"notes":["note"]}""",
        )
        val readRunning = readSettled.copy(id = "r2", running = true)
        val skipped = tool(id = "s1", name = "bash", isError = true, errorCode = "Cancelled")
        val denied = tool(id = "d1", name = "bash", isError = true, errorCode = "Denied")
        val failed = tool(id = "f1", name = "bash", isError = true, errorCode = "CommandFailed")
        val ok = tool(id = "o1", name = "bash")

        val digest = summarizeTurnDigest(listOf(readSettled, readRunning, skipped, denied, failed, ok))
        assertEquals(1, digest.failedCount)
        assertEquals(2, digest.warningCount)
        assertEquals(2, digest.skippedCount)

        val quiet = summarizeTurnDigest(listOf(ok))
        assertEquals(0, quiet.failedCount)
        assertEquals(0, quiet.warningCount)
        assertEquals(0, quiet.skippedCount)
    }

    @Test
    fun errorExcerptTakesFirstThreeNonBlankLines() {
        assertEquals(
            listOf("boom", "line two", "line three"),
            errorExcerptLines("\n  boom  \nline two\n\nline three\nline four\n"),
        )
        assertEquals(emptyList<String>(), errorExcerptLines("  \n \n"))
    }
}
