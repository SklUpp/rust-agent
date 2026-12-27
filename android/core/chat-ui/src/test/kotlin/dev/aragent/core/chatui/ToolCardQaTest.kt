package dev.aragent.core.chatui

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
        assertEquals(listOf("2 files"), p.headerSegments)
        assertEquals("Write 2 files", p.header)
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
        assertEquals("xd resolve", single.headerName)
        assertEquals("xd resolve src/main.rs +1/-1", single.header)
        assertEquals("src/main.rs", single.collapsedInput)
        assertEquals("src/main.rs", single.writeFiles.single().path)
        assertEquals(listOf("old", "new"), single.diffLines.orEmpty().map { it.text })

        val multi = presentation(
            "write",
            """{"path":"xd://resolve","content":"ok"}""",
            output = "Applied: edit",
            detailsJson = """{"applied":["a.kt","b.kt"],"failed":[]}""",
        )
        assertEquals("xd resolve 2 files", multi.header)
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
        assertEquals(listOf("(1 file)"), p.headerSegments)
        assertEquals("Read (1 file)", p.header)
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
        assertEquals("xd resolve", toolDisplayName("xd://resolve"))
        assertEquals("xd reject", toolDisplayName("xd://reject"))

        val reject = presentation(
            "write",
            """{"path":"xd://reject","content":"wrong callsites"}""",
            output = "Discarded: AST Edit: 1 replacement. Reason: wrong callsites",
            detailsJson = """{"discarded":true}""",
        )
        assertEquals("xd reject", reject.headerName)
        assertEquals("xd reject", reject.header)
        assertEquals("", reject.collapsedInput)
        assertEquals("", reject.primaryText)
        assertFalse(reject.header.contains("rejected"))

        val resolve = presentation(
            "write",
            """{"path":"xd://resolve","content":"looks good"}""",
            output = "Applied: AST Edit: 1 replacement. Reason: looks good",
            detailsJson = """{"applied":["src/main.rs"],"failed":[]}""",
        )
        assertEquals("xd resolve", resolve.headerName)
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
}
