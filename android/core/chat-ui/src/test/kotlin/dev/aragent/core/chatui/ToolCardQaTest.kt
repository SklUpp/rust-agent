package dev.aragent.core.chatui

import androidx.compose.ui.graphics.Color
import dev.aragent.core.ui.ToolSyntaxColors
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Pure invariants for the tool-card QA pass: write naming/windows,
 * ast_edit/read/grep header dedup, todo icon-only text, xd naming.
 */
class ToolCardQaTest {

    private fun presentation(
        name: String,
        args: String,
        output: String = "",
        running: Boolean = false,
        detailsJson: String = "",
        isError: Boolean = false,
    ): ToolPresentation = buildToolPresentation(
        ToolRun(
            id = "qa",
            name = name,
            args = args,
            output = output,
            running = running,
            detailsJson = detailsJson,
            isError = isError,
        ),
    )

    @Test
    fun writeSingleHeaderShowsPathNoServiceWords() {
        val p = presentation(
            "write",
            """{"path":"src/Foo.kt","content":"one\ntwo\nthree"}""",
            output = "Successfully wrote 14 bytes to src/Foo.kt",
        )
        assertEquals("Write", p.headerName)
        assertEquals(listOf("src/Foo.kt"), p.headerSegments)
        assertEquals("Write src/Foo.kt", p.header)
        assertEquals("src/Foo.kt", p.collapsedInput)
        assertEquals(listOf(WriteFileDisplay("src/Foo.kt", "one\ntwo\nthree")), p.writeFiles)
        assertEquals(3, writeLineCountOf(p.writeFiles))
        assertEquals("", p.primaryText)
        assertTrue(p.detailsFacts.none { it.contains("applied") })
        assertEquals("one\ntwo\nthree", expandedInputText("write", p))
    }

    @Test
    fun writeMultiHeaderCountsFilesAndCarriesPerFileContent() {
        val p = presentation(
            "write",
            """{"files":[{"path":"a.kt","content":"x\ny"},{"path":"b.kt","content":"z"}]}""",
            output = "Successfully wrote 6 bytes to a.kt",
        )
        assertEquals("Write", p.headerName)
        assertEquals(listOf("2"), p.headerSegments)
        assertEquals("Write 2", p.header)
        assertEquals(listOf(HeaderTokenKind.Meta), p.headerTokens.map { it.kind })
        assertFalse(p.header.contains("[doc]"))
        assertEquals("", p.collapsedInput)
        assertEquals(listOf("a.kt", "b.kt"), p.writeFiles.map { it.path })
        assertEquals(listOf("x\ny", "z"), p.writeFiles.map { it.content })
        assertEquals(3, writeLineCountOf(p.writeFiles))
    }

    @Test
    fun xdResolveWriteHeaderCarriesPathOrFileCount() {
        val single = presentation(
            "write",
            """{"path":"xd://resolve","content":"ok"}""",
            output = "Applied: edit",
            detailsJson = """{"applied":["src/main.rs"],"failed":[],"diff":"-1|old\n+1|new"}""",
        )
        assertEquals("Apply AST", single.headerName)
        assertEquals("Apply AST src/main.rs +1/-1", single.header)
        assertEquals("src/main.rs", single.collapsedInput)
        assertEquals("src/main.rs", single.writeFiles.single().path)
        assertEquals(listOf("old", "new"), single.diffLines.orEmpty().map { it.text })

        val multi = presentation(
            "write",
            """{"path":"xd://resolve","content":"ok"}""",
            output = "Applied: edit",
            detailsJson = """{"applied":["a.kt","b.kt"],"failed":[]}""",
        )
        assertEquals("Apply AST 2", multi.header)
        assertFalse(multi.header.contains("[doc]"))
        assertEquals("", multi.collapsedInput)
        assertEquals(listOf("a.kt", "b.kt"), multi.writeFiles.map { it.path })
    }

    @Test
    fun writeEmptyBackendDiffIsPresentButNotPrefilled() {
        val p = presentation(
            "write",
            """{"path":"src/Same.kt","content":"same\ncontent"}""",
            detailsJson = """{"diff":""}""",
        )
        assertTrue(p.detailsDiffPresent)
        assertEquals(null, p.diffLines)

        val noDiff = presentation(
            "write",
            """{"path":"src/Same.kt","content":"same\ncontent"}""",
            detailsJson = """{"bytes":11}""",
        )
        assertFalse(noDiff.detailsDiffPresent)
        assertEquals(null, noDiff.diffLines)
    }

    @Test
    fun writeLineCountUsesContentOrBackendDiffAdditions() {
        assertEquals(3, writeLineCountOf(listOf(WriteFileDisplay("a.kt", "one\ntwo\nthree"))))
        assertEquals(0, writeLineCountOf(emptyList()))
        val diffOnly = listOf(
            DiffLine("old", DiffKind.Removed, "1"),
            DiffLine("ctx", DiffKind.Context, "1"),
            DiffLine("new", DiffKind.Added, "1"),
            DiffLine("more", DiffKind.Added, "2"),
        )
        // Only Added rows count (Removed/Context excluded).
        assertEquals(2, writeLineCountOf(listOf(WriteFileDisplay("a.kt", "", diffOnly))))
    }

    @Test
    fun astEditStagedHasNoServiceFactsAndPatternPreview() {
        val p = presentation(
            "ast_edit",
            """{"pat":"foo(${'$'}A)","paths":["src/A.kt"]}""",
            output = "src/A.kt (3 replacements):\n-1:old\n+1:new",
            detailsJson = """{"applied":false,"totalReplacements":3}""",
        )
        assertTrue(p.isStaged)
        assertEquals(emptyList<String>(), p.detailsFacts)
        assertTrue(p.factsLines.none { "replacement" in it || "applied" in it || "notes" in it })
        assertEquals("foo(${'$'}A)", p.targetLine)
        assertEquals(listOf("foo(${'$'}A)"), p.headerSegments)
        assertFalse(p.primaryText.contains("replacements"))
    }

    @Test
    fun readHeaderIsFileCountOnlyAndNotesNeverSurface() {
        val p = presentation(
            "read",
            """{"path":"src/Foo.kt","offset":5,"limit":2}""",
            output = "a\nb",
            detailsJson = """{"notes":["heads up"]}""",
        )
        // Package 4: range rides the target (offset 5 limit 2 -> 5-6);
        // no NL meta segment.
        assertEquals(listOf("src/Foo.kt:5-6"), p.headerSegments)
        assertEquals("Read src/Foo.kt:5-6", p.header)
        assertEquals(emptyList<String>(), p.detailsFacts)
        assertEquals(emptyList<String>(), p.factsLines)
    }

    @Test
    fun astGrepHeaderIsOneTokenAndExpandedInputWrapsTarget() {
        val p = presentation("ast_grep", """{"pat":"x","path":"src"}""", output = "*1|hit")
        assertEquals(listOf("x in src"), p.headerSegments)
        assertEquals("x in src", p.collapsedInput)
        assertEquals("x in src", p.targetLine)
        assertEquals("x in src", expandedInputText("ast_grep", p))

        val grep = presentation("grep", """{"pattern":"foo","path":"src"}""", output = "*1|hit")
        assertEquals("foo in src", grep.targetLine)
        assertEquals("foo in src", expandedInputText("grep", grep))

        val noPath = presentation("ast_grep", """{"pat":"x"}""", output = "*1|hit")
        assertEquals(listOf("x"), noPath.headerSegments)
        assertEquals("x", noPath.collapsedInput)
    }

    @Test
    fun todoDisplayLineShowsNoStatusWords() {
        assertEquals("ship it", todoDisplayLine("- [ ] ship it [in_progress]"))
        assertEquals("done thing", todoDisplayLine("- [X] done thing (in progress)"))
        assertEquals("later", todoDisplayLine("└─ ○ later (pending)"))
        val blocked = todoDisplayLine("├─ ! fix build (blocked: waiting on CI)")
        assertEquals("fix build — waiting on CI", blocked)
        for (word in listOf("in_progress", "pending", "completed", "blocked")) {
            assertFalse(blocked.contains(word))
        }
    }

    @Test
    fun xdResolveRejectNamingHasNoServiceProse() {
        assertEquals("Apply AST", toolDisplayName("xd://resolve"))
        assertEquals("Discard AST", toolDisplayName("xd://reject"))

        val reject = presentation(
            "write",
            """{"path":"xd://reject","content":"wrong callsites"}""",
            output = "Discarded: AST Edit: 1 replacement. Reason: wrong callsites",
            detailsJson = """{"discarded":true}""",
        )
        assertEquals("Discard AST", reject.headerName)
        assertEquals("Discard AST", reject.header)
        assertEquals("", reject.collapsedInput)
        assertEquals("", reject.primaryText)
        assertFalse(reject.header.contains("rejected"))

        val resolve = presentation(
            "write",
            """{"path":"xd://resolve","content":"looks good"}""",
            output = "Applied: AST Edit: 1 replacement. Reason: looks good",
            detailsJson = """{"applied":["src/main.rs"],"failed":[]}""",
        )
        assertEquals("Apply AST", resolve.headerName)
        assertEquals("src/main.rs", resolve.collapsedInput)
        assertEquals("", resolve.primaryText)
        assertTrue(resolve.detailsFacts.none { it.contains("applied") })
    }

    @Test
    fun diffStatsUseSlashSeparatorAndOmitZeroParts() {
        assertEquals("+2/-1", formatDiffStats(DiffStats(2, 1)))
        assertEquals("+2", formatDiffStats(DiffStats(2, 0)))
        assertEquals("-1", formatDiffStats(DiffStats(0, 1)))
        assertEquals("", formatDiffStats(DiffStats(0, 0)))
    }

    @Test
    fun segmentStartTruncateDropsWholeSegmentsOnly() {
        val path = "src/tool_demo/write_demo.txt"
        assertEquals(path, segmentStartTruncate(path) { it.length <= 40 })
        assertEquals(
            "…/tool_demo/write_demo.txt",
            segmentStartTruncate(path) { it.length <= 26 },
        )
        assertEquals(
            "…/write_demo.txt",
            segmentStartTruncate(path) { it.length <= 17 },
        )
        // Even when the last segment alone overflows, the cut stays
        // segment-based (single … + / + filename, no ASCII ...).
        assertEquals(
            "…/write_demo.txt",
            segmentStartTruncate(path) { it.length <= 5 },
        )
        assertEquals("plainfile.kt", segmentStartTruncate("plainfile.kt") { false })
    }

    @Test
    fun singleFileAstEditHeaderStatsHideWhenExpanded() {
        assertTrue(astEditHeaderStatsVisible(isAstEdit = true, editFileCount = 1, expanded = false))
        assertFalse(astEditHeaderStatsVisible(isAstEdit = true, editFileCount = 1, expanded = true))
        assertTrue(astEditHeaderStatsVisible(isAstEdit = true, editFileCount = 3, expanded = true))
        assertTrue(astEditHeaderStatsVisible(isAstEdit = false, editFileCount = 1, expanded = true))
    }

    // ---- §6 per-tool slot 3 + §9 helpers ----

    @Test
    fun bashSlotShowsDurationAndFailureCountOnly() {
        assertEquals("131ms", bashCardSlotText(listOf("131ms", "pty"), failed = false))
        assertEquals("×1   131ms", bashCardSlotText(listOf("exit 1", "timed out", "131ms"), failed = true))
        assertEquals(null, bashCardSlotText(listOf("exit 1"), failed = true))
        assertTrue(isDurationFact("2.3s"))
        assertTrue(isDurationFact("2m3s"))
        assertFalse(isDurationFact("exit 1"))
    }

    @Test
    fun evalSlotHidesPythonAndPersistent() {
        assertEquals(null, evalCardSlotText(emptyList(), failed = false))
        assertEquals("↺", evalCardSlotText(listOf("↺"), failed = false))
        assertEquals("js 1.5s", evalCardSlotText(listOf("js", "1.5s"), failed = false))
        assertEquals("× 1.5s", evalCardSlotText(listOf("exit 1", "persistent", "1.5s"), failed = true))
    }

    @Test
    fun gitSlotsPutOpSecondAndResultThird() {
        // Package 4 (owner): git slot3 stays empty — no ✓/count/× segment.
        val changed = presentation(
            "git",
            """{"op":"status"}""",
            detailsJson = """{"files":["a.kt","b.kt"]}""",
        )
        assertEquals(listOf("status"), changed.headerSegments)
        val clean = presentation("git", """{"op":"status"}""")
        assertEquals(listOf("status"), clean.headerSegments)
        val failed = presentation("git", """{"op":"status"}""", isError = true)
        assertEquals(listOf("status"), failed.headerSegments)
        val extra = presentation("git", """{"op":"diff","rev":"HEAD~1","path":"src"}""")
        assertEquals(listOf("diff"), extra.headerSegments)
        assertEquals(listOf("HEAD~1", "src"), extra.factsLines)
    }

    @Test
    fun fullTextTabsPairMultiAndSingle() {
        val pair = fullTextTabs(
            text = "ignored",
            multiFile = false,
            pair = listOf("in1", "in2") to listOf("out1"),
        )
        assertEquals(2, pair?.size)
        assertEquals(listOf("in1", "in2"), pair?.get(0)?.lines)
        assertEquals(listOf("out1"), pair?.get(1)?.lines)
        assertEquals("1/2", fullTextTabPosition(0, 2))
        assertEquals("2/2", fullTextTabPosition(1, 2))
        assertEquals("", fullTextTabPosition(0, 1))
        assertEquals("", fullTextTabPosition(0, 0))
        val single = fullTextTabs(text = "one\ntwo", multiFile = false, pair = null)
        assertEquals(null, single)
        val multi = fullTextTabs(
            text = "── src/A.kt ──\na\nb\n── src/B.kt ──\nc",
            multiFile = true,
            pair = null,
        )
        assertEquals(listOf("A.kt", "B.kt"), multi?.map { it.label })
        assertEquals(listOf("a", "b"), multi?.get(0)?.lines)
        assertEquals(listOf("c"), multi?.get(1)?.lines)
        val oneSection = fullTextTabs(text = "── src/A.kt ──\na", multiFile = true, pair = null)
        assertEquals(null, oneSection)
    }

    @Test
    fun globAndGrepSlotCountsNeverSayLimit() {
        val globDefault = presentation(
            "glob",
            """{"pattern":"**/*","path":"src","limit":50}""",
            output = "a.kt\nb.kt\n",
        )
        assertEquals(listOf("src", "2"), globDefault.headerSegments)
        val globAtLimit = presentation(
            "glob",
            """{"pattern":"*.kt","path":"src","limit":2}""",
            output = "a.kt\nb.kt\n",
        )
        assertEquals(listOf("*.kt in src", "2+"), globAtLimit.headerSegments)
        val grep = presentation(
            "grep",
            """{"pattern":"foo","path":"src","limit":2}""",
            output = "src/a.kt:1:foo\nsrc/a.kt:2:foo\n",
        )
        assertEquals(listOf("foo in src", "2+"), grep.headerSegments)
        val noMatches = presentation("grep", """{"pattern":"foo","path":"src"}""", output = "No matches found")
        assertEquals(listOf("foo in src", "0"), noMatches.headerSegments)
        val ast = presentation("ast_grep", """{"pat":"x","path":"src"}""", output = "*1|hit")
        // ast_grep stays a single pattern-in-path token (no count
        // segment; see astGrepHeaderIsOneTokenAndExpandedInputWrapsTarget).
        assertEquals(listOf("x in src"), ast.headerSegments)
        for (segments in listOf(globDefault, globAtLimit, grep, noMatches, ast).map { it.headerSegments }) {
            assertTrue(
                segments.none {
                    it.contains("limit", ignoreCase = true) || it.contains("лимит", ignoreCase = true)
                },
            )
        }
    }

    @Test
    fun readMultiUsesNamesAndCountAndSingleUsesLineCount() {
        val single = presentation("read", """{"path":"src/Foo.kt"}""", output = "a\nb\nc")
        // Package 4: single read carries no NL meta segment; the range
        // (when the args carry offset/limit) rides the target itself.
        assertEquals(listOf("src/Foo.kt"), single.headerSegments)
        val multi = presentation(
            "read",
            """{"files":["a.kt","b.kt"]}""",
            output = "Note: interpreted as 2 paths: a.kt, b.kt\n\n[a.kt#t]\nx\n\n[b.kt#t]\ny\nz",
        )
        assertEquals(listOf("a.kt, b.kt", "2"), multi.headerSegments)
        assertEquals(null, multi.readLineCount)
    }

    @Test
    fun failedToolNameStaysMonochrome() {
        val syntax = ToolSyntaxColors(
            title = Color(0xFF112233),
            value = Color.Black,
            dim = Color.Gray,
            meta = Color.Gray,
            output = Color.DarkGray,
            label = Color.Black,
            gutter = Color.Gray,
            success = Color.Green,
            error = Color.Red,
        )
        val failed = toolTitleColor(
            statusKind = ToolStatusKind.Failed,
            titleItalic = false,
            syntax = syntax,
            pendingColor = Color.LightGray,
            mutedColor = Color.Gray,
        )
        assertEquals(syntax.title, failed)
        assertFalse(failed == syntax.error)
        assertEquals(
            Color.LightGray,
            toolTitleColor(ToolStatusKind.Pending, false, syntax, Color.LightGray, Color.Gray),
        )
        assertEquals(
            Color.Gray,
            toolTitleColor(ToolStatusKind.Succeeded, true, syntax, Color.LightGray, Color.Gray),
        )
    }

    @Test
    fun deniedToolNameStaysMonochrome() {
        val syntax = ToolSyntaxColors(
            title = Color(0xFF112233),
            value = Color.Black,
            dim = Color.Gray,
            meta = Color.Gray,
            output = Color.DarkGray,
            label = Color.Black,
            gutter = Color.Gray,
            success = Color.Green,
            error = Color.Red,
        )
        val denied = toolTitleColor(
            statusKind = ToolStatusKind.Denied,
            titleItalic = false,
            syntax = syntax,
            pendingColor = Color.LightGray,
            mutedColor = Color.Gray,
        )
        assertEquals(syntax.title, denied)
        assertFalse(denied == syntax.error)
    }

    @Test
    fun stripOutputNoiseDropsOkAndNoteLines() {
        assertEquals("hello\n  Note: x\nworld", stripOutputNoise("\nok\nNote: interpreted as 2 paths\nhello\n  Note: x\nworld\n"))
        assertEquals("kept", stripOutputNoise("kept"))
        assertEquals("", stripOutputNoise("ok\nNote: only noise"))
    }

    @Test
    fun fullTextSplitterHandlesSeparatorsAndSnapshotHeaders() {
        val separated = splitFullTextSections(
            "Note: interpreted as 2 paths: a.kt, b.kt\n\n" +
                "── a.kt ──\nline1\nline2\n\n── b.kt ──\nx\n",
        )
        assertEquals(
            listOf("a.kt" to listOf("line1", "line2"), "b.kt" to listOf("x")),
            separated,
        )
        val snapshots = splitFullTextSections(
            "Note: interpreted as 2 paths: a.kt, b.kt\n\n[a.kt#t]\nline1\nline2\n\n[b.kt#t]\nx\n",
        )
        assertEquals(
            listOf("a.kt" to listOf("line1", "line2"), "b.kt" to listOf("x")),
            snapshots,
        )
        assertEquals(listOf(null to listOf("plain", "text")), splitFullTextSections("plain\ntext\n"))
        assertEquals(emptyList<Pair<String?, List<String>>>(), splitFullTextSections("   \n"))
    }

    @Test
    fun todoBodyHidesZeroCountersAndEmptyPhases() {
        val counts = TodoCounts(active = 1, upcoming = 0, done = 2, blocked = 0)
        assertEquals(listOf(TodoMetaKind.Active, TodoMetaKind.Done), todoVisibleMetaKinds(counts))
        assertEquals(emptyList<TodoMetaKind>(), todoVisibleMetaKinds(TodoCounts(0, 0, 0)))
        val lines = listOf(
            "I. Empty phase",
            "II. Work",
            "- [ ] task",
        )
        assertEquals(listOf("II. Work", "- [ ] task"), visibleTodoBodyLines(lines, emptySet()))
    }

    @Test
    fun detailsSummaryBadgeIsOnlyCustomSlotText() {
        val p = presentation(
            "custom_tool",
            """{"path":"src/Foo.kt"}""",
            detailsJson = """{"summary_badge":"42"}""",
        )
        assertEquals(listOf("src/Foo.kt", "42"), p.headerSegments)
        assertEquals("Custom tool src/Foo.kt 42", p.header)
        val countNoUnit = presentation(
            "custom_tool",
            """{"path":"src/Foo.kt"}""",
            detailsJson = """{"count":7}""",
        )
        assertFalse(countNoUnit.headerSegments.contains("7"))
    }

    @Test
    fun astGrepPreviewTrailerDropsMetaLines() {
        assertEquals(
            listOf("Result limit reached", "Parse issues:"),
            previewGrepTrailer(listOf("  meta: kind=structural", "Result limit reached", "Parse issues:")),
        )
    }

    @Test
    fun commandPseudoPromptsAreStrippedAtRenderBoundary() {
        assertEquals("ls -la", stripCommandPseudoPrompt("$ ls -la"))
        assertEquals("print(1)", stripCommandPseudoPrompt(">>> print(1)"))
        assertEquals("echo ok", stripCommandPseudoPrompt("echo ok"))
    }

    @Test
    fun webSourceDomainStripsSchemePathPortAndUserInfo() {
        assertEquals("example.com", webSourceDomain("https://example.com/a/b?q=1"))
        assertEquals("docs.rs", webSourceDomain("http://docs.rs:8080/x"))
        assertEquals("example.org", webSourceDomain("https://user@example.org/#top"))
        assertEquals("plain.local", webSourceDomain("plain.local/path"))
        assertEquals("", webSourceDomain("  "))
    }

    @Test
    fun digestFailedCountLabelAppendsFailedTotal() {
        val ok = ToolRun(id = "1", name = "read", args = "{}", running = false)
        val bad = ToolRun(id = "2", name = "bash", args = "{}", running = false, isError = true)
        assertEquals("×1", digestFailedCountLabel(listOf(ok, bad)))
        assertEquals("×2", digestFailedCountLabel(listOf(bad, bad)))
        assertEquals(null, digestFailedCountLabel(listOf(ok)))
        val digest = summarizeTurnDigest(listOf(ok, bad))
        assertEquals(
            listOf("2 actions", "1 file changed", "5ms", "×1").map { DigestHeaderSegment(it) },
            turnDigestHeaderSegments(
                digest = digest,
                actionsLabel = "2 actions",
                filesChangedLabel = "1 file changed",
                expanded = true,
                facts = listOf(
                    DigestHeaderSegment("5ms"),
                    digestFailedCountLabel(listOf(ok, bad))?.let { DigestHeaderSegment(it) },
                ),
            ),
        )
    }

    @Test
    fun multiFileToolHeadersNeverCarryDocMarker() {
        val multiWrite = presentation(
            "write",
            """{"files":[{"path":"a.kt","content":"x"},{"path":"b.kt","content":"y"}]}""",
        )
        assertEquals("Write 2", multiWrite.header)
        assertEquals(listOf("2"), multiWrite.headerSegments)
        assertEquals(listOf(HeaderTokenKind.Meta), multiWrite.headerTokens.map { it.kind })

        val multiRead = presentation("read", """{"files":["a.kt","b.kt"]}""")
        assertEquals(listOf("a.kt, b.kt", "2"), multiRead.headerSegments)
        assertEquals(
            listOf(HeaderTokenKind.Value, HeaderTokenKind.Meta),
            multiRead.headerTokens.map { it.kind },
        )

        val multiGlob = presentation("glob", """{"pattern":"*.kt","path":"src"}""", output = "a.kt\nb.kt\n")
        assertEquals(listOf("*.kt in src", "2"), multiGlob.headerSegments)

        val multiXd = presentation(
            "write",
            """{"path":"xd://resolve","content":"ok"}""",
            output = "Applied: edit",
            detailsJson = """{"applied":["a.kt","b.kt"],"failed":[]}""",
        )
        assertEquals("Apply AST 2", multiXd.header)

        for (p in listOf(multiWrite, multiRead, multiGlob, multiXd)) {
            assertFalse("header must not contain [doc]: ${p.header}", p.header.contains("[doc]"))
        }
    }
}
