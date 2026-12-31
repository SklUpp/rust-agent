package dev.aragent.core.chatui

import dev.aragent.core.ui.formatSessionSize
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ToolMetaPillsTest {

    private fun tool(
        name: String,
        args: String = "{}",
        output: String = "",
        detailsJson: String = "",
        durationMs: Long? = null,
    ): ToolRun = ToolRun(
        id = "t1",
        name = name,
        args = args,
        output = output,
        running = false,
        detailsJson = detailsJson,
        durationMs = durationMs,
    )

    private fun pills(
        tool: ToolRun,
        maxChars: Int = META_PILL_MAX_CHARS,
    ): List<MetaPillSegment> =
        toolMetaPills(tool, buildToolPresentation(tool), maxChars)

    // ---- metaPillTruncate ----

    @Test
    fun metaPillTruncateKeepsTextWithinCap() {
        assertEquals("short", metaPillTruncate("short", maxChars = 12))
        assertEquals("123456789012", metaPillTruncate("123456789012", maxChars = 12))
    }

    @Test
    fun metaPillTruncateCapsWithTrailingEllipsisInsideCap() {
        val result = metaPillTruncate("commandfailed", maxChars = 8)
        assertEquals("command…", result)
        assertEquals(8, result.length)
        assertTrue(result.endsWith("…"))
        assertFalse(result.startsWith("…"))
    }

    @Test
    fun metaPillTruncateTrimsWhitespaceAtCutBeforeEllipsis() {
        assertEquals("abc…", metaPillTruncate("abc def", maxChars = 5))
    }

    @Test
    fun metaPillTruncateHandlesTinyAndNonPositiveCaps() {
        assertEquals("…", metaPillTruncate("abc", maxChars = 1))
        assertEquals("", metaPillTruncate("abc", maxChars = 0))
        assertEquals("", metaPillTruncate("abc", maxChars = -3))
    }

    // ---- read ----

    @Test
    fun readSingleUsesRangeWhenPresent() {
        val pills = readMetaPills(listOf("src/A.kt:130-150"), lineCount = 200)
        assertEquals(listOf(MetaPillSegment("130-150", MetaPillIcon.Lines)), pills)
    }

    @Test
    fun readSingleUsesLineCountWithoutRange() {
        val pills = readMetaPills(listOf("src/A.kt"), lineCount = 120)
        assertEquals(listOf(MetaPillSegment("120", MetaPillIcon.Lines)), pills)
    }

    @Test
    fun readSingleEmptyWithoutRangeOrCount() {
        assertTrue(readMetaPills(listOf("src/A.kt"), lineCount = null).isEmpty())
        assertTrue(readMetaPills(listOf("src/A.kt"), lineCount = 0).isEmpty())
    }

    @Test
    fun readMultiUsesFileCount() {
        val pills = readMetaPills(listOf("a.kt", "b.kt", "c.kt"), lineCount = 40)
        assertEquals(listOf(MetaPillSegment("3", MetaPillIcon.File)), pills)
    }

    @Test
    fun readToolDispatchesSingleLineCount() {
        val result = pills(tool("read", args = """{"path":"src/A.kt"}""", output = "one\ntwo"))
        assertEquals(listOf(MetaPillSegment("2", MetaPillIcon.Lines)), result)
    }

    // ---- write ----

    @Test
    fun writeSingleShowsFileCountAndWrittenLines() {
        val pills = writeMetaPills(listOf(WriteFileDisplay("a.txt", "1\n2\n3")))
        assertEquals(
            listOf(
                MetaPillSegment("1", MetaPillIcon.File),
                MetaPillSegment("3", MetaPillIcon.Lines),
            ),
            pills,
        )
    }

    @Test
    fun writeMultiCountsFilesAndSumsLines() {
        val pills = writeMetaPills(
            listOf(
                WriteFileDisplay("a.txt", "one"),
                WriteFileDisplay("b.txt", "two\nthree"),
            ),
        )
        assertEquals(
            listOf(
                MetaPillSegment("2", MetaPillIcon.File),
                MetaPillSegment("3", MetaPillIcon.Lines),
            ),
            pills,
        )
    }

    @Test
    fun writeEmptyContentOmitsLinesAndEmptyFilesYieldNothing() {
        assertEquals(
            listOf(MetaPillSegment("1", MetaPillIcon.File)),
            writeMetaPills(listOf(WriteFileDisplay("a.txt", ""))),
        )
        assertTrue(writeMetaPills(emptyList()).isEmpty())
    }

    @Test
    fun writeToolDispatchesCounts() {
        val result = pills(
            tool("write", args = """{"path":"a.txt","content":"one\ntwo"}"""),
        )
        assertEquals(
            listOf(
                MetaPillSegment("1", MetaPillIcon.File),
                MetaPillSegment("2", MetaPillIcon.Lines),
            ),
            result,
        )
    }

    // ---- edit / apply_patch / ast_edit ----

    @Test
    fun editSingleSplitsAddedAndRemovedTones() {
        val pills = editMetaPills(DiffStats(added = 3, removed = 2), fileCount = 1)
        assertEquals(
            listOf(
                MetaPillSegment("+3", tone = MetaPillTone.Added),
                MetaPillSegment("-2", tone = MetaPillTone.Removed),
            ),
            pills,
        )
    }

    @Test
    fun editMultiPrefixesFileCount() {
        val pills = editMetaPills(DiffStats(added = 5, removed = 0), fileCount = 2)
        assertEquals(
            listOf(
                MetaPillSegment("2", MetaPillIcon.File),
                MetaPillSegment("+5", tone = MetaPillTone.Added),
            ),
            pills,
        )
        assertEquals(
            listOf(MetaPillSegment("-4", tone = MetaPillTone.Removed)),
            editMetaPills(DiffStats(added = 0, removed = 4), fileCount = 1),
        )
    }

    @Test
    fun editWithoutChangesYieldsNothingForSingleFile() {
        assertTrue(editMetaPills(DiffStats(0, 0), fileCount = 1).isEmpty())
    }

    // ---- bash / eval duration ----

    @Test
    fun durationMetaPillFormatsSharedScale() {
        assertEquals("123ms", durationMetaPill(123)?.text)
        assertEquals("1.5s", durationMetaPill(1500)?.text)
        assertEquals("1m30s", durationMetaPill(90_000)?.text)
    }

    @Test
    fun durationMetaPillIsTextOnlyWithoutMultiplierBadge() {
        val pill = durationMetaPill(1500)
        assertEquals(MetaPillSegment("1.5s"), pill)
        assertNull(pill?.icon)
        assertFalse(pill!!.text.contains("×"))
    }

    @Test
    fun durationMetaPillLocalizesMilliseconds() {
        // Wave 1.1: sub-second durations localize in Russian locales.
        assertEquals("141 мс", durationMetaPill(141, russianLocale = true)?.text)
        assertEquals("141ms", durationMetaPill(141, russianLocale = false)?.text)
        assertEquals("141ms", formatMetaDuration(141, russianLocale = false))
        assertEquals("1.5s", formatMetaDuration(1500, russianLocale = true))
    }

    @Test
    fun durationMetaPillNullForUnknownOrZeroDuration() {
        assertNull(durationMetaPill(null))
        assertNull(durationMetaPill(0L))
        assertNull(durationMetaPill(-5L))
    }

    @Test
    fun bashAndEvalDispatchDurationOnly() {
        val bash = pills(
            tool("bash", args = """{"command":"ls"}""", durationMs = 1500L),
        )
        assertEquals(listOf(MetaPillSegment("1.5s")), bash)
        val eval = pills(
            tool("eval", args = """{"language":"py","code":"1"}""", durationMs = 250L),
        )
        assertEquals(listOf(MetaPillSegment("250ms")), eval)
    }

    @Test
    fun bashFallsBackToDetailsWallTime() {
        val result = pills(
            tool("bash", args = """{"command":"true"}""", detailsJson = """{"wallTimeMs":42}"""),
        )
        assertEquals(listOf(MetaPillSegment("42ms")), result)
    }

    // ---- grep / ast_grep ----

    @Test
    fun grepShowsFileAndMatchCounts() {
        val pills = grepMetaPills(fileCount = 2, matchCount = 7)
        assertEquals(
            listOf(
                MetaPillSegment("2", MetaPillIcon.File),
                MetaPillSegment("7", MetaPillIcon.GrepMatch),
            ),
            pills,
        )
    }

    @Test
    fun grepKeepsZeroMatchCountWithoutFilePill() {
        assertEquals(
            listOf(MetaPillSegment("0", MetaPillIcon.GrepMatch)),
            grepMetaPills(fileCount = 0, matchCount = 0),
        )
    }

    @Test
    fun grepOmitsUnknownCounts() {
        assertTrue(grepMetaPills(fileCount = null, matchCount = null).isEmpty())
    }

    @Test
    fun grepToolDispatchesDetailsCounts() {
        val result = pills(
            tool(
                "grep",
                args = """{"pattern":"needle"}""",
                detailsJson = """{"matches":4,"matchingFiles":2}""",
            ),
        )
        assertEquals(
            listOf(
                MetaPillSegment("2", MetaPillIcon.File),
                MetaPillSegment("4", MetaPillIcon.GrepMatch),
            ),
            result,
        )
    }

    // ---- glob / find ----

    @Test
    fun globMetaPillUsesFolderIconAndKeepsZero() {
        assertEquals(MetaPillSegment("12", MetaPillIcon.Folder), globMetaPill(12))
        assertEquals(MetaPillSegment("0", MetaPillIcon.Folder), globMetaPill(0))
        assertNull(globMetaPill(null))
        assertNull(globMetaPill(-1))
    }

    @Test
    fun globAndFindDispatchFolderCount() {
        assertEquals(
            listOf(MetaPillSegment("2", MetaPillIcon.Folder)),
            pills(
                tool(
                    "glob",
                    args = """{"pattern":"*.kt"}""",
                    output = "a.kt\nb.kt\n",
                    detailsJson = """{"count":2}""",
                ),
            ),
        )
        assertEquals(
            listOf(MetaPillSegment("5", MetaPillIcon.Folder)),
            pills(tool("find", args = """{"query":"needle"}""", detailsJson = """{"count":5}""")),
        )
    }

    @Test
    fun globSentinelLineIsNotCountedAsPath() {
        assertEquals(
            listOf(MetaPillSegment("0", MetaPillIcon.Folder)),
            pills(
                tool(
                    "glob",
                    args = """{"pattern":"*.kt"}""",
                    output = "No files found matching pattern",
                ),
            ),
        )
        assertEquals(
            listOf(MetaPillSegment("1", MetaPillIcon.Folder)),
            pills(
                tool(
                    "glob",
                    args = """{"pattern":"*.kt"}""",
                    output = "src/a.kt\n",
                ),
            ),
        )
    }

    // ---- task ----

    @Test
    fun taskMetaPillMapsKnownRoles() {
        assertEquals("Explorer", taskMetaPill("explorer")?.text)
        assertEquals("Reviewer", taskMetaPill(" Reviewer ")?.text)
        assertNull(taskMetaPill("other"))
        assertNull(taskMetaPill(null))
    }

    @Test
    fun taskToolDispatchesRoleLabel() {
        val result = pills(
            tool("task", args = """{"agent_type":"explorer","prompt":"look"}"""),
        )
        assertEquals(listOf(MetaPillSegment("Explorer")), result)
    }

    // ---- memory ----

    @Test
    fun memoryShowsCountAndCheckState() {
        val pills = memoryMetaPills(count = 3, failed = false)
        assertEquals(
            listOf(
                MetaPillSegment("3", MetaPillIcon.Memory),
                MetaPillSegment(icon = MetaPillIcon.Check),
            ),
            pills,
        )
    }

    @Test
    fun memoryFailureShowsBlockedStateInErrorTone() {
        val pills = memoryMetaPills(count = 1, failed = true)
        assertEquals(
            listOf(
                MetaPillSegment("1", MetaPillIcon.Memory),
                MetaPillSegment(icon = MetaPillIcon.Blocked, tone = MetaPillTone.Error),
            ),
            pills,
        )
        assertEquals(
            listOf(MetaPillSegment(icon = MetaPillIcon.Check)),
            memoryMetaPills(count = null, failed = false),
        )
    }

    @Test
    fun memoryRunningOmitsCheckStateSegment() {
        assertEquals(
            listOf(MetaPillSegment("2", MetaPillIcon.Memory)),
            memoryMetaPills(count = 2, failed = false, running = true),
        )
        assertTrue(memoryMetaPills(count = null, failed = false, running = true).isEmpty())
        // Failure still reports its blocked error segment.
        assertEquals(
            listOf(MetaPillSegment(icon = MetaPillIcon.Blocked, tone = MetaPillTone.Error)),
            memoryMetaPills(count = null, failed = true, running = true),
        )
        // Dispatcher passes the running flag through.
        val running = pills(
            tool("retain", args = """{"items":[{"content":"x"}]}""", detailsJson = """{"count":1}""")
                .copy(running = true),
        )
        assertEquals(listOf(MetaPillSegment("1", MetaPillIcon.Memory)), running)
    }

    @Test
    fun recallStaysSinglePillWithoutFalseCheck() {
        // Wave 1.1: Recall is one `[▣ N]` pill — never a false `[✓]`,
        // including a zero hit count; Retain/MemoryEdit keep the pair.
        assertEquals(
            listOf(MetaPillSegment("0", MetaPillIcon.Memory)),
            memoryMetaPills(count = 0, failed = false, pairedState = false),
        )
        assertEquals(
            listOf(MetaPillSegment("5", MetaPillIcon.Memory)),
            memoryMetaPills(count = 5, failed = false, running = true, pairedState = false),
        )
        assertTrue(
            memoryMetaPills(count = null, failed = false, pairedState = false).isEmpty(),
        )
        val recall = pills(
            tool("recall", args = """{"query":"x"}""", detailsJson = """{"count":0}"""),
        )
        assertEquals(listOf(MetaPillSegment("0", MetaPillIcon.Memory)), recall)
        val memoryEdit = pills(
            tool(
                "memory_edit",
                args = """{"op":"forget"}""",
                detailsJson = """{"count":2}""",
            ),
        )
        assertEquals(
            listOf(
                MetaPillSegment("2", MetaPillIcon.Memory),
                MetaPillSegment(icon = MetaPillIcon.Check),
            ),
            memoryEdit,
        )
    }

    @Test
    fun retainMemoryToolDispatchesCountAndState() {
        val result = pills(
            tool("retain", args = """{"items":[{"content":"x"}]}""", detailsJson = """{"count":2}"""),
        )
        assertEquals(
            listOf(
                MetaPillSegment("2", MetaPillIcon.Memory),
                MetaPillSegment(icon = MetaPillIcon.Check),
            ),
            result,
        )
    }

    // ---- todo ----

    @Test
    fun todoMetaPillShowsDoneOverTotalWithCheckboxIcon() {
        val counts = TodoCounts(active = 1, upcoming = 1, done = 2, inProgress = 1, blocked = 0, total = 4)
        assertEquals(MetaPillSegment("2/4", MetaPillIcon.Todo), todoMetaPill(counts))
        assertNull(todoMetaPill(null))
        assertNull(todoMetaPill(TodoCounts(active = 0, upcoming = 0, done = 0, total = 0)))
    }

    @Test
    fun todoToolDispatchesProgressWithCheckboxIcon() {
        val details = """{"phases":[{"tasks":[""" +
            """{"content":"a","status":"completed"},""" +
            """{"content":"b","status":"pending"}]}]}"""
        val result = pills(tool("todo", detailsJson = details))
        assertEquals(listOf(MetaPillSegment("1/2", MetaPillIcon.Todo)), result)
    }

    // ---- ask ----

    @Test
    fun askMetaPillShowsAnsweredOverTotalAndClamps() {
        assertEquals("1/3", askMetaPill(answered = 1, total = 3)?.text)
        assertEquals(MetaPillIcon.Ask, askMetaPill(answered = 1, total = 3)?.icon)
        assertEquals("3/3", askMetaPill(answered = 5, total = 3)?.text)
        assertEquals("0/2", askMetaPill(answered = -1, total = 2)?.text)
        assertNull(askMetaPill(answered = 0, total = 0))
    }

    @Test
    fun askToolDispatchesAnsweredOverTotalWithHelpIcon() {
        val result = pills(
            tool(
                "ask",
                args = """{"questions":[{"question":"q1"},{"question":"q2"}]}""",
            ),
        )
        assertEquals(listOf(MetaPillSegment("0/2", MetaPillIcon.Ask)), result)
    }

    // ---- git ----

    @Test
    fun gitMetaPillsShowBranchOrFileCountNeverBoth() {
        assertEquals(
            listOf(MetaPillSegment("main", MetaPillIcon.Branch)),
            gitMetaPills(branch = "main", fileCount = null),
        )
        assertEquals(
            listOf(MetaPillSegment("5", MetaPillIcon.File)),
            gitMetaPills(branch = null, fileCount = 5),
        )
        // Branch wins when both are present; never two segments.
        assertEquals(
            listOf(MetaPillSegment("main", MetaPillIcon.Branch)),
            gitMetaPills(branch = "main", fileCount = 5),
        )
        assertEquals(
            listOf(MetaPillSegment("5", MetaPillIcon.File)),
            gitMetaPills(branch = "  ", fileCount = 5),
        )
        assertTrue(gitMetaPills(branch = "  ", fileCount = null).isEmpty())
    }

    @Test
    fun gitToolDispatchesBranchAndCounts() {
        assertEquals(
            listOf(MetaPillSegment("main", MetaPillIcon.Branch)),
            pills(
                tool(
                    "git",
                    args = """{"op":"info"}""",
                    detailsJson = """{"op":"info","inRepo":true,"headKind":"ref","branch":"main"}""",
                ),
            ),
        )
        assertEquals(
            listOf(MetaPillSegment("7", MetaPillIcon.File)),
            pills(tool("git", args = """{"op":"files"}""", detailsJson = """{"op":"files","count":7}""")),
        )
        assertEquals(
            listOf(MetaPillSegment("3", MetaPillIcon.File)),
            pills(
                tool(
                    "git",
                    args = """{"op":"status"}""",
                    detailsJson = """{"op":"status","staged":1,"unstaged":2,"untracked":0}""",
                ),
            ),
        )
    }

    // ---- web_search / web_fetch ----

    @Test
    fun webSearchMetaPillShowsGlobeCount() {
        assertEquals(MetaPillSegment("4", MetaPillIcon.Globe), webSearchMetaPill(4))
        assertNull(webSearchMetaPill(null))
        assertNull(webSearchMetaPill(-1))
    }

    @Test
    fun webSearchToolDispatchesCount() {
        val result = pills(
            tool(
                "web_search",
                args = """{"query":"rust"}""",
                detailsJson = """{"count":3,"sources":[{"title":"t","url":"https://e.com"}]}""",
            ),
        )
        assertEquals(listOf(MetaPillSegment("3", MetaPillIcon.Globe)), result)
    }

    @Test
    fun webFetchMetaPillPrefersSizeForSuccess() {
        val pill = webFetchMetaPill(statusCode = 200, sizeBytes = 2048)
        assertEquals(formatSessionSize(2048), pill?.text)
        assertEquals(MetaPillIcon.Link, pill?.icon)
    }

    @Test
    fun webFetchMetaPillShowsCodeForHttpErrorOrMissingSize() {
        assertEquals("404", webFetchMetaPill(statusCode = 404, sizeBytes = 512)?.text)
        assertEquals("200", webFetchMetaPill(statusCode = 200, sizeBytes = null)?.text)
        assertNull(webFetchMetaPill(statusCode = null, sizeBytes = null))
    }

    @Test
    fun webFetchToolDispatchesStatusAndSize() {
        val result = pills(
            tool(
                "web_fetch",
                args = """{"url":"https://e.com"}""",
                output = "hello",
                detailsJson = """{"status":200}""",
            ),
        )
        assertEquals(listOf(MetaPillSegment("5 B", MetaPillIcon.Link)), result)
    }

    // ---- error pill ----

    @Test
    fun errorPillPrefersExitCodeNumber() {
        val pill = errorPillSegment("command exited with code 128", exitCode = 128)
        assertEquals("128", pill?.text)
        assertEquals(MetaPillTone.Error, pill?.tone)
        assertNull(pill?.icon)
    }

    @Test
    fun errorPillIgnoresZeroExitCodeAndFallsBackToMessage() {
        assertEquals("timeout", errorPillSegment("timeout", exitCode = 0)?.text)
        assertEquals("failed", errorPillSegment("failed", exitCode = 0)?.text)
        assertEquals("exit", errorPillSegment("exit 0", exitCode = 0)?.text)
    }

    @Test
    fun errorPillTakesFirstWordOfMessage() {
        assertEquals("timeout", errorPillSegment("  timeout waiting for shell")?.text)
        assertEquals("daemon", errorPillSegment("daemon\nrestarted")?.text)
        assertNull(errorPillSegment("   "))
    }

    @Test
    fun errorPillKeepsKnownWordsUncropped() {
        // Wave 1.1: the wider ~88-96dp cap keeps these whole.
        assertEquals("NotFound", errorPillSegment("NotFound: missing file")?.text)
        assertEquals("Timeout", errorPillSegment("Timeout waiting")?.text)
        assertEquals("Denied", errorPillSegment("Denied by policy")?.text)
        assertEquals("Invalid", errorPillSegment("Invalid argument")?.text)
        assertEquals("exit 128", errorPillSegment("exit 128")?.text)
        assertEquals("exit 128", errorPillSegment("exit code 128: command failed")?.text)
    }

    @Test
    fun errorPillSegmentKeepsFullTextForFade() {
        // The segment carries the full word; ToolMetaPill truncates
        // the display to ERROR_PILL_MAX_CHARS and right-fades.
        val pill = errorPillSegment("supercalifragilistic")
        assertEquals("supercalifragilistic", pill?.text)
        assertEquals("abcdefghij", errorPillSegment("abcdefghij", maxChars = 5)?.text)
    }

    // ---- dispatcher ----

    @Test
    fun unknownToolYieldsNoMetaPills() {
        assertTrue(pills(tool("think", args = """{"thoughts":"hmm"}""")).isEmpty())
    }

    @Test
    fun astGrepAndShellDispatchLikeGrepAndBash() {
        assertEquals(
            listOf(MetaPillSegment("1", MetaPillIcon.File), MetaPillSegment("2", MetaPillIcon.GrepMatch)),
            pills(tool("ast_grep", args = """{"pattern":"x"}""", detailsJson = """{"matches":2,"matchingFiles":1}""")),
        )
        assertEquals(
            listOf(MetaPillSegment("42ms")),
            pills(tool("shell", args = """{"command":"true"}""", durationMs = 42L)),
        )
    }

    @Test
    fun applyPatchAndAstEditDispatchLikeEdit() {
        val details = """{"added":3,"deleted":1}"""
        val expected = pills(tool("edit", detailsJson = details))
        assertEquals(expected, pills(tool("apply_patch", detailsJson = details)))
        assertEquals(expected, pills(tool("ast_edit", detailsJson = details)))
    }
}
