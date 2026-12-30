package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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
        assertEquals("Edit src/Foo.kt +2/-1", buildToolPresentation(tool).header)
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
        // Package 4: no NL meta segment in the read header.
        assertEquals("Read src/Foo.kt", buildToolPresentation(tool).header)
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
    fun aggregateDurationUsesExplicitDurationsAndRunningElapsed() {
        fun tool(id: String, start: Long?, finish: Long?, running: Boolean = false) = ToolRun(
            id = id, name = "read", args = "{}", running = running, startedAt = start, finishedAt = finish,
        )
        // Settled tools without durationMs never contribute: their
        // finished-started spans are ignored entirely.
        assertNull(aggregateDurationMs(listOf(tool("1", 1_000L, 3_000L), tool("2", 2_000L, 6_000L))))
        assertNull(aggregatePillLabel(listOf(tool("1", 1_000L, 3_000L), tool("2", 2_000L, 6_000L))))
        // Settled tools sum their positive durationMs; stamps are
        // ignored even when they disagree (span would be 8s here).
        val settled = listOf(
            tool("1", 1_000L, 9_000L).copy(durationMs = 2_000L),
            tool("2", 2_000L, 6_000L).copy(durationMs = 3_000L),
        )
        assertEquals(5_000L, aggregateDurationMs(settled))
        assertEquals("5s", aggregatePillLabel(settled))
        // Zero/negative durationMs counts as absent.
        assertNull(aggregateDurationMs(listOf(tool("1", 1_000L, 9_000L).copy(durationMs = 0L))))
        assertNull(aggregateDurationMs(listOf(tool("1", 1_000L, 9_000L).copy(durationMs = -1L))))
        // Running tools contribute live elapsed (nowMs - startedAt)
        // on top of settled durations; without nowMs they add nothing.
        assertEquals(
            4_000L,
            aggregateDurationMs(
                listOf(
                    tool("1", 1_000L, 3_000L).copy(durationMs = 1_000L),
                    tool("2", 2_000L, null, running = true),
                ),
                nowMs = 5_000L,
            ),
        )
        assertEquals(3_000L, aggregateDurationMs(listOf(tool("2", 2_000L, null, running = true)), nowMs = 5_000L))
        assertNull(aggregateDurationMs(listOf(tool("2", 2_000L, null, running = true))))
        // Zero-length orphan rows (createdAt == finishedAt, no
        // durationMs) contribute nothing alongside counted tools.
        val orphan = ToolRun(
            id = "o", name = "bash", args = "{}", running = false,
            createdAt = 5_000L, finishedAt = 5_000L,
        )
        assertEquals(1_000L, aggregateDurationMs(listOf(tool("1", 1_000L, 2_000L).copy(durationMs = 1_000L), orphan)))
        assertNull(aggregateDurationMs(listOf(orphan)))
        // No countable durations.
        assertNull(aggregateDurationMs(listOf(tool("1", null, null), tool("2", 1_000L, null))))
        assertNull(aggregateDurationMs(emptyList()))
        assertTrue(aggregateElapsedTickEnabled(listOf(tool("1", 1_000L, null, running = true))))
        assertFalse(aggregateElapsedTickEnabled(listOf(tool("1", 1_000L, 2_000L))))
        // Single-tool pill: settled without durationMs renders no
        // pill; with durationMs it uses it over any stamp span.
        // Failed tools keep the pill (time, not status), but only
        // from durationMs.
        val failed = tool("f", 1_000L, 2_500L).copy(isError = true)
        assertNull(toolPillLabel(failed, nowMs = 9_999L))
        assertEquals("1.5s", toolPillLabel(failed.copy(durationMs = 1_500L), nowMs = 9_999L))
        assertNull(toolPillLabel(tool("n", 1_000L, 2_500L), nowMs = 1_000L))
        assertNull(toolPillLabel(tool("n", null, null), nowMs = 1_000L))
        val withDuration = tool("d", 1_000L, 9_000L).copy(durationMs = 1_500L)
        assertEquals("1.5s", toolPillLabel(withDuration, nowMs = 9_999L))
        val durationOnly = ToolRun(
            id = "d2", name = "read", args = "{}", running = false, durationMs = 2_000L,
        )
        assertEquals(2_000L, aggregateDurationMs(listOf(durationOnly)))
    }


    // ---- per-message prompt token segment (footer formula) ----

    @Test
    fun messagePromptTokensClampsInputTokens() {
        assertEquals(100L, messagePromptTokens(tokensIn = 100L))
        assertEquals(null, messagePromptTokens(tokensIn = null))
        assertEquals(0L, messagePromptTokens(0L))
        assertEquals(0L, messagePromptTokens(tokensIn = -5L))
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
        // Settled elapsed comes only from durationMs: the
        // finished-started span alone renders no label.
        assertNull(toolElapsedLabel(finished))
        assertEquals("2.5s", toolElapsedLabel(finished.copy(durationMs = 2_500L)))
        assertEquals("3ms", toolElapsedLabel(finished.copy(finishedAt = 1_003L, durationMs = 3L)))
    }

    // ---- turn digest live header ----

    @Test
    fun digestLiveSummaryCountsCurrentToolAndBuckets() {
        fun run(id: String, name: String, running: Boolean) =
            ToolRun(id = id, name = name, args = "{}", running = running)
        val live = summarizeTurnDigest(
            listOf(run("1", "read", false), run("2", "glob", true), run("3", "edit", true)),
        )
        assertTrue(live.isRunning)
        assertEquals("Edit", live.currentToolName)
        val entries = digestGroupEntries(live)
        assertEquals(
            listOf(
                DigestGroupEntry(DigestGroupKind.Explored, 2),
                DigestGroupEntry(DigestGroupKind.Edited, 1),
            ),
            entries,
        )
        val selection = selectDigestGroups(
            entries = entries,
            availableWidthPx = 1_000,
            labelWidthPx = { 50 },
            separatorWidthPx = 5,
            overflowWidthPx = { ops -> 20 + ops },
        )
        assertEquals(entries, selection.visible)
        assertEquals(0, selection.overflowOps)
        val done = summarizeTurnDigest(listOf(run("1", "read", false), run("2", "glob", false)))
        assertFalse(done.isRunning)
        assertEquals("Glob", done.currentToolName)
        val xd = summarizeTurnDigest(
            listOf(
                ToolRun(
                    id = "4",
                    name = "write",
                    args = """{"path":"xd://resolve","content":"ok"}""",
                    running = false,
                ),
            ),
        )
        assertEquals("Apply AST", xd.currentToolName)
    }

    @Test
    fun digestFinalSummaryOrdersCategoriesAndChangedFiles() {
        fun done(id: String, name: String, args: String = "{}") =
            ToolRun(id = id, name = name, args = args, running = false)
        val noFiles = summarizeTurnDigest(listOf(done("1", "read"), done("2", "bash")))
        assertEquals(2, noFiles.toolCount)
        assertTrue(noFiles.changedFiles.isEmpty())
        assertEquals(
            listOf(
                DigestGroupEntry(DigestGroupKind.Explored, 1),
                DigestGroupEntry(DigestGroupKind.Ran, 1),
            ),
            digestGroupEntries(noFiles),
        )
        val withFiles = summarizeTurnDigest(
            listOf(
                done("1", "edit", """{"path":"src/Foo.kt","oldText":"a","newText":"b"}"""),
                done("2", "read"),
            ),
        )
        assertEquals(listOf("src/Foo.kt"), withFiles.changedFiles)
        assertEquals(
            listOf(
                DigestGroupEntry(DigestGroupKind.Explored, 1),
                DigestGroupEntry(DigestGroupKind.Edited, 1),
            ),
            digestGroupEntries(withFiles),
        )
        val withFilesEntries = digestGroupEntries(withFiles)
        assertEquals(
            0,
            selectDigestGroups(
                entries = withFilesEntries,
                availableWidthPx = 1_000,
                labelWidthPx = { 50 },
                separatorWidthPx = 5,
                overflowWidthPx = { ops -> 20 + ops },
            ).overflowOps,
        )
        val other = summarizeTurnDigest(listOf(done("3", "todo", """{"op":"view"}""")))
        assertEquals(
            listOf(DigestGroupEntry(DigestGroupKind.Todo, 1)),
            digestGroupEntries(other),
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

    // ---- turn footer collapsed segments: cacheRead icon segment ----

    @Test
    fun footerCollapsedKeysIncludeCacheOnlyWhenPositive() {
        val base = ChatTurnSummary(
            hasAssistant = true, tokensIn = 100L, tokensOut = 50L, cacheRead = null,
        )
        assertEquals(listOf("in", "out"), turnFooterCollapsedSegmentKeys(base))
        assertEquals(listOf("in", "out"), turnFooterCollapsedSegmentKeys(base.copy(cacheRead = 0L)))
        // Positive backend cacheRead shows one icon segment.
        assertEquals(listOf("in", "out", "cache"), turnFooterCollapsedSegmentKeys(base.copy(cacheRead = 2_048L)))
        // No token input known -> no in/out segments.
        assertEquals(emptyList<String>(), turnFooterCollapsedSegmentKeys(base.copy(tokensIn = null)))
        assertEquals(
            listOf("cache"),
            turnFooterCollapsedSegmentKeys(base.copy(tokensIn = null, cacheRead = 2_048L)),
        )
        // Package 6: hasAssistant no longer gates token segments.
        assertEquals(listOf("in", "out"), turnFooterCollapsedSegmentKeys(base.copy(hasAssistant = false)))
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
        // D.1: tok/s rate segment removed from the footer entirely.
        assertFalse("rate" in collapsed)
        assertFalse("rate" in detail)
        // Package 6: cost/premium removed from UI entirely.
        assertEquals(emptyList<String>(), detail)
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
        assertEquals("2/7", todoHeaderProgress(withCurrent))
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
        assertEquals("1/3", todoHeaderProgress(counts))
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

    @Test
    fun fullViewDefaultsToNoWrapForCommandToolFamilies() {
        assertTrue(fullViewDefaultsNoWrap("bash"))
        assertTrue(fullViewDefaultsNoWrap("shell"))
        assertTrue(fullViewDefaultsNoWrap("git"))
        assertTrue(fullViewDefaultsNoWrap("eval"))
        // Case/whitespace normalized through identity.
        assertTrue(fullViewDefaultsNoWrap(" BASH "))
        assertFalse(fullViewDefaultsNoWrap("read"))
        assertFalse(fullViewDefaultsNoWrap("edit"))
        assertFalse(fullViewDefaultsNoWrap("grep"))
        assertFalse(fullViewDefaultsNoWrap("write"))
        assertFalse(fullViewDefaultsNoWrap(""))
    }

    @Test
    fun commandCompartmentsApplyOnlyToShellFamily() {
        assertTrue(usesCommandCompartments("bash"))
        assertTrue(usesCommandCompartments("shell"))
        assertTrue(usesCommandCompartments("BASH"))
        assertFalse(usesCommandCompartments("eval"))
        assertFalse(usesCommandCompartments("git"))
        assertFalse(usesCommandCompartments("read"))
        assertFalse(usesCommandCompartments("custom_tool"))
    }

    @Test
    fun outputCopyTextPrefersLivePartialThenFinalThenFallback() {
        // Streaming: live partial output wins over stale final output.
        assertEquals("line 1\nline 2", toolOutputCopyText(true, "line 1\nline 2", "old", "fallback"))
        // Running without partial: falls back to the final output.
        assertEquals("done", toolOutputCopyText(true, "", "done", "fallback"))
        // Settled: final output, else the synthesized full text.
        assertEquals("done", toolOutputCopyText(false, "partial", "done", "fallback"))
        assertEquals("full", toolOutputCopyText(false, "", "", "full"))
        // Leading blank/"ok"/Note noise is stripped from the copy payload.
        assertEquals("result", toolOutputCopyText(false, "", "\nok\nNote: ignored\n\nresult\n", "fallback"))
    }

    @Test
    fun stepKeyComposesTurnIdAndStepIndex() {
        val steps = listOf(
            Step(index = 1, items = emptyList(), turnId = "turn-1"),
            Step(index = 2, items = emptyList(), turnId = "turn-1"),
        )
        assertEquals(listOf("turn-1#1", "turn-1#2"), steps.map { it.key })
    }

    private fun parseToolArgsForTest(raw: String): Map<String, JsonValue>? = parseToolJsonObject(raw)?.entries
}
