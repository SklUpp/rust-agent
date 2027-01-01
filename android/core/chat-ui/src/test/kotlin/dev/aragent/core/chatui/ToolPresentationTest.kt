package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontStyle
import org.junit.Test

class ToolPresentationTest {

    // ---- middleTruncate ----

    @Test
    fun middleTruncateShortTextUnchanged() {
        assertEquals("short", middleTruncate("short", maxChars = 52))
        assertEquals("abcde", middleTruncate("abcde", maxChars = 5))
    }

    @Test
    fun middleTruncateBelowMinimumWidthUnchanged() {
        assertEquals("abcdef", middleTruncate("abcdef", maxChars = 3))
    }

    @Test
    fun middleTruncateMiddleTruncatesToMaxChars() {
        val text = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJ"
        val result = middleTruncate(text, maxChars = 20)
        assertEquals("abcdefghijk…CDEFGHIJ", result)
        assertEquals(20, result.length)
    }

    @Test
    fun middleTruncatePreservesLongExtensionWhole() {
        val result = middleTruncate("abcdefghijklmnopqrstuvwxyz.extensionlong", maxChars = 20)
        assertEquals("abcde….extensionlong", result)
        assertTrue(result.endsWith(".extensionlong"))
    }

    @Test
    fun endTruncateKeepsHeadAndNeverLeadsWithEllipsis() {
        assertEquals("short", endTruncate("short", maxChars = 52))
        assertEquals("abcdefghij…", endTruncate("abcdefghijklmnopqrstuvwxyz", maxChars = 11))
        assertEquals("…", endTruncate("abcdef", maxChars = 1))
        val result = endTruncate("a".repeat(80), maxChars = 52)
        assertEquals(52, result.length)
        assertTrue(result.startsWith("a"))
        assertTrue(result.endsWith("…"))
    }

    // ---- headerDeclaredArgKeys ----

    private fun strArgs(vararg pairs: Pair<String, String>): Map<String, JsonValue> =
        pairs.associate { (key, value) -> key to JsonValue.Str(value) }

    @Test
    fun headerDeclaredArgKeysBashDeclaresCommand() {
        val args = strArgs("command" to "ls -la", "cwd" to "/tmp")
        assertEquals(
            setOf("command", "cmd"),
            headerDeclaredArgKeys("bash", args, "ls -la"),
        )
    }

    @Test
    fun headerDeclaredArgKeysEmptyArgsOrBlankCollapsedDeclaresNothing() {
        assertEquals(
            emptySet<String>(),
            headerDeclaredArgKeys("bash", emptyMap(), "ls -la"),
        )
        assertEquals(
            emptySet<String>(),
            headerDeclaredArgKeys("read", strArgs("path" to "src/Foo.kt"), ""),
        )
    }

    @Test
    fun headerDeclaredArgKeysFirstKeyGuardAcceptsExactKeyValueLine() {
        val args = strArgs("path" to "src/Foo.kt")
        assertEquals(
            setOf("path"),
            headerDeclaredArgKeys("custom_tool", args, "path: src/Foo.kt"),
        )
    }

    @Test
    fun headerDeclaredArgKeysFirstKeyGuardRejectsNonExactCollapsedInput() {
        val args = strArgs("path" to "src/Foo.kt")
        assertEquals(
            emptySet<String>(),
            headerDeclaredArgKeys("custom_tool", args, "path: src/Foo.kt (modified)"),
        )
    }

    @Test
    fun headerDeclaredArgKeysFirstKeyGuardRejectsMultilineAndLongValues() {
        val multiline = strArgs("note" to "a\nb")
        assertEquals(
            emptySet<String>(),
            headerDeclaredArgKeys("custom_tool", multiline, "note: a\nb"),
        )
        val longValue = "x".repeat(61)
        val longArgs = strArgs("note" to longValue)
        assertEquals(
            emptySet<String>(),
            headerDeclaredArgKeys("custom_tool", longArgs, "note: $longValue"),
        )
    }

    @Test
    fun headerDeclaredArgKeysFirstKeyGuardRejectsUnknownKey() {
        val args = strArgs("other" to "v")
        assertEquals(
            emptySet<String>(),
            headerDeclaredArgKeys("custom_tool", args, "missing: v"),
        )
    }

    // ---- detailsDiffLines ----

    private fun detailsWithDiff(diffJsonEscaped: String): String =
        """{"diff":"$diffJsonEscaped"}"""

    @Test
    fun detailsDiffLinesStripsSingleFileHeadersBeforeHunk() {
        val json = detailsWithDiff(
            """--- a/one.txt\n+++ b/one.txt\n@@ -1,3 +1,3 @@\n-1|old\n+1|new\n 1|ctx""",
        )
        assertEquals(
            listOf(
                DiffLine(text = "@@ -1,3 +1,3 @@", kind = DiffKind.Context),
                DiffLine(text = "old", kind = DiffKind.Removed, number = "1"),
                DiffLine(text = "new", kind = DiffKind.Added, number = "1"),
                DiffLine(text = "ctx", kind = DiffKind.Context, number = "1"),
            ),
            detailsDiffLines(json),
        )
    }

    @Test
    fun detailsDiffLinesStripsMultiFileHeaderPairsBeforeEachHunk() {
        val json = detailsWithDiff(
            """--- a/one.txt\n+++ b/one.txt\n@@ -1 +1 @@\n-1|old one\n+1|new one\n--- a/two.txt\n+++ b/two.txt\n@@ -5 +5 @@\n-5|old two\n+5|new two""",
        )
        assertEquals(
            listOf(
                DiffLine(text = "@@ -1 +1 @@", kind = DiffKind.Context),
                DiffLine(text = "old one", kind = DiffKind.Removed, number = "1"),
                DiffLine(text = "new one", kind = DiffKind.Added, number = "1"),
                DiffLine(text = "@@ -5 +5 @@", kind = DiffKind.Context),
                DiffLine(text = "old two", kind = DiffKind.Removed, number = "5"),
                DiffLine(text = "new two", kind = DiffKind.Added, number = "5"),
            ),
            detailsDiffLines(json),
        )
    }

    @Test
    fun detailsDiffLinesKeepsHeaderLikeContentLineMidHunk() {
        val json = detailsWithDiff(
            """@@ -1,2 +1,2 @@\n--- removed text\n+added""",
        )
        assertEquals(
            listOf(
                DiffLine(text = "@@ -1,2 +1,2 @@", kind = DiffKind.Context),
                DiffLine(text = "-- removed text", kind = DiffKind.Removed),
                DiffLine(text = "added", kind = DiffKind.Added),
            ),
            detailsDiffLines(json),
        )
    }

    @Test
    fun detailsDiffLinesKeepsContentLineBeforeNextFileHeaderPair() {
        val json = detailsWithDiff(
            """@@ -1,1 +1,1 @@\n--- removed text\n--- a/two.txt\n+++ b/two.txt\n@@ -1,1 +1,1 @@\n+new""",
        )
        assertEquals(
            listOf(
                DiffLine(text = "@@ -1,1 +1,1 @@", kind = DiffKind.Context),
                DiffLine(text = "-- removed text", kind = DiffKind.Removed),
                DiffLine(text = "@@ -1,1 +1,1 @@", kind = DiffKind.Context),
                DiffLine(text = "new", kind = DiffKind.Added),
            ),
            detailsDiffLines(json),
        )
    }

    @Test
    fun detailsDiffLinesStripsOldAggregateHeadersBeforeNumberedRows() {
        // Old aggregate shape: ---/+++ pair with no @@ hunk header,
        // numbered rows follow directly.
        val json = detailsWithDiff(
            """--- a/one.txt\n+++ b/one.txt\n-1|old\n+1|new\n 1|ctx""",
        )
        assertEquals(
            listOf(
                DiffLine(text = "old", kind = DiffKind.Removed, number = "1"),
                DiffLine(text = "new", kind = DiffKind.Added, number = "1"),
                DiffLine(text = "ctx", kind = DiffKind.Context, number = "1"),
            ),
            detailsDiffLines(json),
        )
    }

    @Test
    fun detailsDiffLinesStripsBarePathHeadersBeforeNumberedRows() {
        // Bare-path shape: ---/+++ headers carry the plain path (no
        // a/ b/ prefixes), still with no @@ line before the rows.
        val json = detailsWithDiff(
            """--- one.txt\n+++ one.txt\n-1|old\n+1|new""",
        )
        assertEquals(
            listOf(
                DiffLine(text = "old", kind = DiffKind.Removed, number = "1"),
                DiffLine(text = "new", kind = DiffKind.Added, number = "1"),
            ),
            detailsDiffLines(json),
        )
    }

    @Test
    fun detailsDiffLinesAbsentOrBlankDiffIsNull() {
        assertNull(detailsDiffLines(""))
        assertNull(detailsDiffLines("""{"path":"src/Foo.kt"}"""))
        assertNull(detailsDiffLines(detailsWithDiff("")))
    }

    // ---- parseToolJsonObject (kotlinx.serialization replacement) ----

    @Test
    fun parseToolJsonObjectDecodesNestedScalarsAndUnicodeEscapes() {
        val root = parseToolJsonObject(
            """{"text":"caf\u00e9 \"x\"","count":42,"ratio":1.5,"on":true,"off":false,"nil":null,"items":[1,"two",{"deep":[false]}]}""",
        )
        assertEquals(JsonValue.Str("café \"x\""), root?.entries?.get("text"))
        assertEquals(JsonValue.Scalar("42"), root?.entries?.get("count"))
        assertEquals(JsonValue.Scalar("1.5"), root?.entries?.get("ratio"))
        assertEquals(JsonValue.Scalar("true"), root?.entries?.get("on"))
        assertEquals(JsonValue.Scalar("false"), root?.entries?.get("off"))
        assertEquals(JsonValue.Scalar("null"), root?.entries?.get("nil"))
        assertEquals(
            JsonValue.Arr(
                listOf(
                    JsonValue.Scalar("1"),
                    JsonValue.Str("two"),
                    JsonValue.Obj(mapOf("deep" to JsonValue.Arr(listOf(JsonValue.Scalar("false"))))),
                ),
            ),
            root?.entries?.get("items"),
        )
    }

    @Test
    fun parseToolJsonObjectMalformedTruncatedOrNonObjectIsNull() {
        assertNull(parseToolJsonObject(""))
        assertNull(parseToolJsonObject("   "))
        assertNull(parseToolJsonObject("""{"diff":"-1|old"""))
        assertNull(parseToolJsonObject("""{"a":}"""))
        assertNull(parseToolJsonObject("""["not","object"]"""))
        assertNull(parseToolJsonObject("not json"))
        assertNull(detailsDiffLines("""{"diff":"+1|new"""))
    }

    @Test
    fun truncatedStreamingArgsStillPreviewViaPartialString() {
        val p = presentation("bash", """{"command":"ls -la""")
        assertEquals("ls -la", p.collapsedInput)
    }

    // ---- stripReadSnapshotHeader ----

    @Test
    fun stripReadSnapshotHeaderMatchingPathStripsHeaderAndBlankSeparator() {
        val text = "[src/Foo.kt#abc123]\n\nline one\nline two"
        assertEquals("line one\nline two", stripReadSnapshotHeader(text, "src/Foo.kt"))
    }

    @Test
    fun stripReadSnapshotHeaderMatchingPathWithoutBlankSeparator() {
        val text = "[src/Foo.kt#abc]\nline"
        assertEquals("line", stripReadSnapshotHeader(text, "src/Foo.kt"))
    }

    @Test
    fun stripReadSnapshotHeaderMismatchedPathLeavesTextUnchanged() {
        val text = "[src/Other.kt#abc]\n\nline"
        assertEquals(text, stripReadSnapshotHeader(text, "src/Foo.kt"))
    }

    @Test
    fun stripReadSnapshotHeaderNullHintStripsHeader() {
        val text = "[src/Foo.kt#abc]\nline"
        assertEquals("line", stripReadSnapshotHeader(text, null))
    }

    @Test
    fun stripReadSnapshotHeaderNonSnapshotTextUnchanged() {
        val text = "hello\nworld"
        assertEquals(text, stripReadSnapshotHeader(text, "src/Foo.kt"))
    }

    // ---- stripWriteSuccessSentence ----

    @Test
    fun stripWriteSuccessSentenceSingleLineBecomesEmpty() {
        assertEquals(
            "",
            stripWriteSuccessSentence("Successfully wrote 42 bytes to src/Foo.kt"),
        )
    }

    @Test
    fun stripWriteSuccessSentenceKeepsFollowingLines() {
        val text = "Successfully wrote 42 bytes to src/Foo.kt\nsecond line\nthird"
        assertEquals("second line\nthird", stripWriteSuccessSentence(text))
    }

    @Test
    fun stripWriteSuccessSentenceNonMatchingTextUnchanged() {
        val text = "Wrote file\nsecond"
        assertEquals(text, stripWriteSuccessSentence(text))
        assertEquals("", stripWriteSuccessSentence(""))
    }

    // ---- expanded targetLine / factsLines / payload (argsText) ----

    private fun presentation(
        name: String,
        args: String,
        output: String = "",
        detailsJson: String = "",
    ): ToolPresentation = buildToolPresentation(
        ToolRun(id = "c1", name = name, args = args, output = output, running = false, detailsJson = detailsJson),
    )

    @Test
    fun xdToolDisplayNameHumanizesLastSegment() {
        // Resolution devices display as the actual call
        // (`Apply AST` / `Discard AST`): no literal xd:// or
        // inherited Write/ApplyPatch label, no trailing colon.
        assertEquals("Apply AST", toolDisplayName("xd://resolve"))
        assertEquals("Discard AST", toolDisplayName("xd://reject"))
        assertEquals("Do thing", toolDisplayName("xd://demo_tools/do_thing"))
        assertEquals("Read", toolDisplayName("read"))
        assertEquals("Web search", toolDisplayName("web_search"))
        assertEquals("Web fetch", toolDisplayName("web_fetch"))
        assertEquals("Apply patch", toolDisplayName("apply_patch"))
        assertEquals("Apply patch", toolDisplayName("APPLY_PATCH"))
        assertEquals("AST grep", toolDisplayName("ast_grep"))
        assertEquals("AST edit", toolDisplayName("ast_edit"))
        assertEquals("Custom tool", toolDisplayName("custom_tool"))
        assertFalse(toolDisplayName("apply_patch").contains("_"))
        assertFalse(toolDisplayName("apply_patch").endsWith(":"))
        val p = presentation("xd://resolve", """{"path":"demo_tools.py"}""")
        assertEquals("Apply AST", p.headerName)
        assertEquals("Apply AST demo_tools.py", p.header)
        assertFalse(p.header.contains("xd://"))
        assertFalse(p.collapsedInput.contains("xd://"))
    }

    @Test
    fun todoInitOpFactOmitted() {
        val init = presentation("todo", """{"op":"init","items":[{"content":"ship it"}]}""")
        assertTrue(init.factsLines.none { it == "init" })
        val append = presentation("todo", """{"op":"append","items":[{"content":"ship it"}]}""")
        assertTrue(append.factsLines.contains("append"))
        assertEquals("", init.collapsedInput)
        assertEquals("", append.collapsedInput)
    }

    @Test
    fun failedWebSearchSurfacesDetailsErrorWhenOutputBlank() {
        val p = buildToolPresentation(
            ToolRun(
                id = "w1",
                name = "web_search",
                args = """{"query":"news"}""",
                output = "",
                running = false,
                isError = true,
                detailsJson = """{"error":"provider unreachable"}""",
            ),
        )
        assertEquals("provider unreachable", p.primaryText)
    }
    @Test
    fun targetLineBashIsFullCommandWithoutDollarPrefix() {
        val p = presentation("bash", """{"command":"echo  hello   world","cwd":"sub"}""")
        assertEquals("echo hello world", p.targetLine)
        assertEquals("sub", p.commandCwd)
        assertEquals(emptyList<String>(), p.factsLines)
    }

    @Test
    fun bodyDedupeDropsEchoedBashInvocationLine() {
        val p = presentation("bash", """{"command":"ls"}""", output = "ls\nout")
        assertEquals("out", p.primaryText)
    }

    @Test
    fun bodyDedupePreservesReadFirstLineEqualToPath() {
        val p = presentation("read", """{"path":"notes.txt"}""", output = "notes.txt\nsecond line")
        assertEquals("notes.txt\nsecond line", p.primaryText)
    }

    @Test
    fun factsStringValueTrueFalseAreNotFlagFormatted() {
        // Eval language occupies the collapsed header segment (below),
        // so neither language nor title is repeated as a fact.
        assertEquals(
            emptyList<String>(),
            presentation("eval", """{"language":"py","code":"x","title":"true"}""").factsLines,
        )
        assertEquals(
            "true",
            presentation("bash", """{"command":"ls","cwd":"true"}""").commandCwd,
        )
    }

    @Test
    fun evalHeaderShowsLanguageNotTitle() {
        val titled = presentation("eval", """{"language":"py","code":"x","title":"Run checks"}""")
        assertEquals("", titled.collapsedInput)
        assertEquals("", titled.targetLine)
        assertEquals(emptyList<String>(), titled.headerSegments)
        assertEquals(emptyList<String>(), titled.factsLines)
        assertEquals(
            setOf("language"),
            headerDeclaredArgKeys(
                "eval",
                strArgs("title" to "Run checks", "language" to "py"),
                "py",
            ),
        )
    }

    @Test
    fun evalHeaderFallsBackToLanguageWithoutTitle() {
        val untitled = presentation("eval", """{"language":"py","code":"x"}""")
        assertEquals("", untitled.collapsedInput)
        assertEquals("", untitled.targetLine)
        val blankTitle = presentation("eval", """{"language":"py","code":"x","title":"   "}""")
        assertEquals("", blankTitle.collapsedInput)
        // Blank collapsed input declares nothing; the language header
        // segment declares the language arg.
        assertEquals(
            emptySet<String>(),
            headerDeclaredArgKeys("eval", strArgs("language" to "py", "code" to "x"), ""),
        )
        assertEquals(
            setOf("language"),
            headerDeclaredArgKeys("eval", strArgs("language" to "py", "code" to "x"), "py"),
        )
    }

    @Test
    fun factsGenericBlankValuesDroppedNoDanglingSegment() {
        val p = presentation("custom_tool", """{"path":"src/Foo.kt","mode":"","count":3}""")
        assertEquals(listOf("3"), p.factsLines)
    }

    @Test
    fun targetLineReadIsFullUntruncatedPath() {
        val path = "src/" + "a".repeat(80) + ".kt"
        val p = presentation("read", """{"path":"$path"}""")
        assertEquals(path, p.targetLine)
        assertTrue(p.targetLine.length > 52)
    }

    @Test
    fun targetLineAstEditJoinsPathsWithMoreSuffixBeyondTwo() {
        val many = presentation(
            "ast_edit",
            """{"ops":[{"pat":"x","out":"y"}],"paths":["a.kt","b.kt","c.kt","d.kt"]}""",
        )
        assertEquals("a.kt; b.kt (+2 more)", many.targetLine)
        assertEquals(emptyList<String>(), many.factsLines)
        val two = presentation("ast_edit", """{"paths":["a.kt","b.kt"]}""")
        assertEquals("a.kt; b.kt", two.targetLine)
        val fallback = presentation("ast_edit", """{"pat":"foo(A)"}""")
        assertEquals("foo(A)", fallback.targetLine)
    }

    @Test
    fun factsReadIsEmptyRangeLivesInBodyLines() {
        // Read header carries only the bracketed file count; offset/
        // limit never surface as header facts (user QA).
        assertEquals(
            emptyList<String>(),
            presentation("read", """{"path":"x.kt","offset":5,"limit":10}""").factsLines,
        )
        assertEquals(
            emptyList<String>(),
            presentation("read", """{"path":"x.kt","offset":0,"limit":10}""").factsLines,
        )
        assertEquals(emptyList<String>(), presentation("read", """{"path":"x.kt"}""").factsLines)
    }

    @Test
    fun factsGrepWhitelistDropsZeroSkipAndTargetKeys() {
        val p = presentation(
            "grep",
            """{"pattern":"foo","path":"src","case":true,"multiline":true,"context":2,"skip":0,"limit":50,"gitignore":false}""",
        )
        assertEquals(
            listOf("!gi", "ctx 2", "≣"),
            p.factsLines,
        )
        // case:true is the engine default (omitted); case:false is a fact.
        assertEquals(
            listOf("aa"),
            presentation("grep", """{"pattern":"foo","case":false}""").factsLines,
        )
    }

    @Test
    fun factsGlobAndAstGrepShowNonDefaultsOnlyPathLivesInTarget() {
        // `hidden` is suppressed entirely (jargon to users), true or false.
        assertEquals(
            emptyList<String>(),
            presentation("glob", """{"pattern":"*.kt","path":"src","hidden":true,"limit":5}""").factsLines,
        )
        assertEquals(
            emptyList<String>(),
            presentation("glob", """{"pattern":"*.kt","hidden":false,"limit":5}""").factsLines,
        )
        assertEquals(
            listOf("!gi"),
            presentation("glob", """{"pattern":"*.kt","gitignore":false}""").factsLines,
        )
        assertEquals(
            "*.kt in src",
            presentation("glob", """{"pattern":"*.kt","path":"src","hidden":true,"limit":5}""").targetLine,
        )
        assertEquals(
            listOf("skip 3"),
            presentation("ast_grep", """{"pat":"x","path":"src","skip":3}""").factsLines,
        )
        assertEquals(
            "x in src",
            presentation("ast_grep", """{"pat":"x","path":"src","skip":3}""").targetLine,
        )
    }

    @Test
    fun factsBashOmitsDefaultTimeoutAndShowsTrueFlagsOnly() {
        assertEquals(
            emptyList<String>(),
            presentation("bash", """{"command":"ls","timeout":300}""").factsLines,
        )
        assertEquals(
            listOf("pty"),
            presentation("bash", """{"command":"ls","timeout":30,"pty":true,"async":false}""").factsLines,
        )
    }

    @Test
    fun factsEvalExcludesLanguageHeaderFactAndDefaultTimeout() {
        val p = presentation(
            "eval",
            """{"language":"py","code":"print(1)","title":"Cell","timeout":30,"reset":true}""",
        )
        assertEquals(listOf("↺"), p.factsLines)
        assertEquals("", p.collapsedInput)
    }

    @Test
    fun factsWebSearchDedupesLimitAliasAndOmitsDefault() {
        assertEquals(
            listOf("⏱ w"),
            presentation("web_search", """{"query":"q","recency":"week","limit":5,"num_search_results":9}""").factsLines,
        )
        // Limit is never a slot-3 fact (neither alias).
        assertEquals(
            emptyList<String>(),
            presentation("web_search", """{"query":"q","num_search_results":7}""").factsLines,
        )
        assertEquals(
            emptyList<String>(),
            presentation("web_search", """{"query":"q","limit":10}""").factsLines,
        )
    }

    @Test
    fun factsAskHasNoNumberedOrMultiFacts() {
        val p = presentation("ask", """{"questions":[{"question":"A?"},{"question":"B?","multi":true}]}""")
        assertEquals(emptyList<String>(), p.factsLines)
    }

    @Test
    fun factsTodoShowsOpAndProgress() {
        val p = presentation(
            "todo",
            """{"op":"start","task":"x"}""",
            detailsJson = """{"phases":[{"name":"P","tasks":[{"content":"x","status":"completed"},{"content":"y","status":"pending"}]}]}""",
        )
        assertEquals(listOf("start", "1/2"), p.factsLines)
        assertEquals("", p.collapsedInput)
        val noArgs = presentation(
            "todo",
            "{}",
            detailsJson = """{"phases":[{"name":"P","tasks":[{"content":"x","status":"completed"},{"content":"y","status":"completed"},{"content":"z","status":"pending"}]}]}""",
        )
        assertEquals(listOf("2/3"), noArgs.factsLines)
        assertEquals("", noArgs.collapsedInput)
    }

    @Test
    fun factsEditFamilyCarriesNothing() {
        val p = presentation(
            "edit",
            """{"path":"src/Foo.kt","oldText":"old","newText":"new"}""",
            detailsJson = """{"diff":"-1|old\n+1|new"}""",
        )
        assertEquals(emptyList<String>(), p.factsLines)
        assertEquals("", p.argsText)
    }

    // ---- detailsFacts: shared details projection (camel + snake) ----

    @Test
    fun detailsFactsBashCamelExitAndWall() {
        val p = presentation(
            "bash",
            """{"command":"ls"}""",
            detailsJson = """{"exitCode":3,"wallTimeMs":1500}""",
        )
        assertEquals(listOf("exit 3", "1.5s"), p.detailsFacts)
        assertEquals(listOf("exit 3", "1.5s"), p.factsLines)
    }

    @Test
    fun detailsFactsBashSnakeTimedOutCancelled() {
        val p = presentation(
            "shell",
            """{"command":"ls"}""",
            detailsJson = """{"exit_code":2,"timed_out":true,"cancelled":true}""",
        )
        assertEquals(listOf("exit 2", "timed out", "cancelled"), p.detailsFacts)
    }

    @Test
    fun detailsFactsBashTimeoutEffectiveWinsOverRequestedArg() {
        val p = presentation(
            "bash",
            """{"command":"ls","timeout":9999}""",
            detailsJson = """{"timeoutSeconds":3600,"requestedTimeoutSeconds":9999,"wallTimeMs":500}""",
        )
        assertEquals(listOf("500ms"), p.detailsFacts)
        // Timeout facts are suppressed; duration stays.
        assertEquals(listOf("500ms"), p.factsLines)
    }

    @Test
    fun detailsFactsBashTimeoutDisabledAndDefaultsOmitted() {
        val disabled = presentation(
            "bash",
            """{"command":"ls"}""",
            detailsJson = """{"timeoutDisabled":true,"exitCode":0}""",
        )
        assertEquals(emptyList<String>(), disabled.detailsFacts)
        val defaults = presentation(
            "bash",
            """{"command":"ls"}""",
            detailsJson = """{"timeoutSeconds":300,"timedOut":false,"cancelled":false,"wallTimeMs":0}""",
        )
        assertEquals(emptyList<String>(), defaults.detailsFacts)
        assertEquals(emptyList<String>(), defaults.factsLines)
    }

    @Test
    fun detailsFactsEvalSnakeAndPersistent() {
        val p = presentation(
            "eval",
            """{"language":"py","code":"x"}""",
            detailsJson = """{"exit_code":1,"timed_out":true,"stateless":false}""",
        )
        assertEquals(emptyList<String>(), p.detailsFacts)
        val camel = presentation(
            "eval",
            """{"language":"py","code":"x"}""",
            detailsJson = """{"exitCode":4,"timedOut":true,"cancelled":true,"persistent":true}""",
        )
        assertEquals(emptyList<String>(), camel.detailsFacts)
        val timed = presentation(
            "eval",
            """{"language":"py","code":"x"}""",
            detailsJson = """{"wallTimeMs":1500}""",
        )
        assertEquals(listOf("1.5s"), timed.detailsFacts)
        // Default stateless / zero exit render nothing.
        val plain = presentation(
            "eval",
            """{"language":"py","code":"x"}""",
            detailsJson = """{"exit_code":0,"stateless":true}""",
        )
        assertEquals(emptyList<String>(), plain.detailsFacts)
    }

    @Test
    fun detailsFactsReadNotesAreInlineOnlyNeverCounted() {
        val many = presentation(
            "read",
            """{"path":"a.txt"}""",
            detailsJson = """{"notes":["one","two"]}""",
        )
        assertEquals(emptyList<String>(), many.detailsFacts)
        assertEquals(emptyList<String>(), many.factsLines)
        val one = presentation(
            "read",
            """{"path":"a.txt"}""",
            detailsJson = """{"notes":["one"]}""",
        )
        assertEquals(emptyList<String>(), one.detailsFacts)
        val none = presentation(
            "read",
            """{"path":"a.txt"}""",
            detailsJson = """{"notes":[]}""",
        )
        assertEquals(emptyList<String>(), none.detailsFacts)
    }

    @Test
    fun detailsFactsEditBatchAndApplyPatchIndicators() {
        val batch = presentation(
            "edit",
            """{"path":"src/Foo.kt","oldText":"a","newText":"b"}""",
            detailsJson = """{"appliedCount":2,"failedIndex":2}""",
        )
        assertEquals(listOf("failed @3"), batch.detailsFacts)
        val patch = presentation(
            "apply_patch",
            """{"patch":"x"}""",
            detailsJson = """{"applied":["a.txt"],"failed":["b.txt","c.txt"]}""",
        )
        assertEquals(listOf("failed 2"), patch.detailsFacts)
        val patchOk = presentation(
            "apply_patch",
            """{"patch":"x"}""",
            detailsJson = """{"applied":["a.txt"],"failed":[]}""",
        )
        assertEquals(emptyList<String>(), patchOk.detailsFacts)
    }

    @Test
    fun detailsFactsAstEditNeverProjectsServiceCounts() {
        val staged = presentation(
            "ast_edit",
            """{"paths":["src/A.kt"]}""",
            detailsJson = """{"applied":false,"totalReplacements":3,"parseErrors":["e1","e2"]}""",
        )
        assertEquals(emptyList<String>(), staged.detailsFacts)
        assertEquals(emptyList<String>(), staged.factsLines)
        val total = presentation(
            "ast_edit",
            """{"paths":["src/A.kt"]}""",
            detailsJson = """{"parseErrorsTotal":5,"total_replacements":1}""",
        )
        assertEquals(emptyList<String>(), total.detailsFacts)
    }

    @Test
    fun detailsFactsMissingMalformedOrUnknownToolIsEmpty() {
        assertEquals(emptyList<String>(), detailsFactsOf("bash", ""))
        assertEquals(emptyList<String>(), detailsFactsOf("bash", "not json"))
        assertEquals(emptyList<String>(), detailsFactsOf("bash", """{"other":1}"""))
        assertEquals(emptyList<String>(), detailsFactsOf("custom_tool", """{"exitCode":3}"""))
        assertEquals(emptyList<String>(), detailsFactsOf("bash", """{"exitCode":"x"}"""))
    }

    @Test
    fun detailsFactsUseCustomLabelsNotHardcodedEnglish() {
        val labels = DetailsFactsLabels(
            exit = { code -> "выход $code" },
            timedOut = "время вышло",
            cancelled = "отменено!",
            timeoutOff = "⏱ выкл!",
            timeoutSeconds = { seconds -> "⏱ $seconds с!" },
            requestedSeconds = { seconds -> "запрош $seconds с" },
            persistent = "постоянный!",
            failedAt = { index -> "ошибка @$index" },
            appliedCount = { count -> "применено $count" },
            failedCount = { count -> "провалено $count" },
            replacements = { count -> "замен: $count" },
        )
        assertEquals(
            listOf("выход 2", "время вышло", "отменено!"),
            detailsFactsOf(
                "bash",
                """{"exitCode":2,"timedOut":true,"cancelled":true,"timeoutSeconds":60,"requestedTimeoutSeconds":90}""",
                labels,
            ),
        )
        assertEquals(
            emptyList<String>(),
            detailsFactsOf("bash", """{"timeoutDisabled":true}""", labels),
        )
        assertEquals(
            emptyList<String>(),
            detailsFactsOf(
                "eval",
                """{"exitCode":1,"timedOut":true,"cancelled":true,"persistent":true}""",
                labels,
            ),
        )
        assertEquals(
            emptyList<String>(),
            detailsFactsOf("read", """{"notes":["a","b"]}""", labels),
        )
        assertEquals(
            listOf("ошибка @1"),
            detailsFactsOf("edit", """{"failedIndex":0,"appliedCount":3}""", labels),
        )
        assertEquals(
            listOf("провалено 2"),
            detailsFactsOf("apply_patch", """{"failed":["a","b"],"applied":["x"]}""", labels),
        )
        assertEquals(
            emptyList<String>(),
            detailsFactsOf("ast_edit", """{"parseErrors":["e1","e2"],"totalReplacements":3}""", labels),
        )
        // Plumbing: buildToolPresentation facts come from the labels too.
        val p = buildToolPresentation(
            ToolRun(
                id = "c2", name = "bash", args = """{"command":"ls","timeout":9999}""",
                output = "", running = false,
                detailsJson = """{"exitCode":2,"timedOut":true,"cancelled":true,"timeoutSeconds":60,"requestedTimeoutSeconds":90}""",
            ),
            factsLabels = labels,
        )
        assertEquals(
            listOf("выход 2", "время вышло", "отменено!"),
            p.detailsFacts,
        )
        assertTrue(p.factsLines.none { it.startsWith("exit ") || it == "timed out" || it == "cancelled" })
    }

    @Test
    fun factsCustomToolFallsBackToGenericSecondaryLines() {
        // Header declares the first entry (path); the rest are facts.
        val p = presentation("custom_tool", """{"path":"src/Foo.kt","mode":"fast","count":3}""")
        assertEquals(listOf("fast", "3"), p.factsLines)
    }

    @Test
    fun factsUnparseableArgsAreTemptyAndNeverRawJson() {
        val p = presentation("custom_tool", "not json at all")
        assertEquals(emptyList<String>(), p.factsLines)
        assertEquals("", p.argsText)
    }

    @Test
    fun payloadWriteContentIsUnlabeledAndNotAFact() {
        val p = presentation(
            "write",
            """{"path":"src/Foo.kt","content":"line1\nline2"}""",
            output = "Successfully wrote 12 bytes to src/Foo.kt",
        )
        assertEquals("line1\nline2", p.argsText)
        assertEquals(emptyList<String>(), p.factsLines)
        assertEquals("src/Foo.kt", p.targetLine)
        assertEquals("", p.primaryText)
    }

    @Test
    fun writeHeaderCarriesFilenameLikeEdit() {
        val p = presentation(
            "write",
            """{"path":"src/Foo.kt","content":"draft: hello"}""",
            output = "Successfully wrote 12 bytes to src/Foo.kt",
        )
        assertEquals("Write", p.headerName)
        assertEquals(listOf("src/Foo.kt"), p.headerSegments)
        assertEquals("Write src/Foo.kt", p.header)
        assertEquals("src/Foo.kt", p.collapsedInput)
    }

    @Test
    fun payloadMarkdownGateExcludesWriteAndEvalCode() {
        fun uses(name: String) = payloadUsesMarkdown(
            canonicalToolName = name,
            spec = ToolRendererRegistry.specFor(name),
            expandedText = "code",
            argsText = "code",
        )
        assertFalse(uses("write"))
        assertFalse(uses("eval"))
        assertFalse(uses("think"))
        assertTrue(uses("read"))
    }

    @Test
    fun globLimitFactIsNeverRendered() {
        val p = buildToolPresentation(
            ToolRun(
                id = "g1", name = "glob", running = false,
                args = """{"pattern":"*.kt","limit":5}""",
            ),
        )
        assertEquals(emptyList<String>(), p.factsLines)
    }

    @Test
    fun payloadThinkThoughtsAndEvalCodeAreVerbatim() {
        val think = presentation("think", """{"thoughts":"deep\nthought"}""", output = "---")
        assertEquals("deep\nthought", think.argsText)
        assertEquals(emptyList<String>(), think.factsLines)
        val eval = presentation("eval", """{"language":"py","code":"print(1)\nprint(2)"}""", output = "1\n2")
        // Code no longer masquerades as a `code: ...` labeled arg line.
        assertEquals("print(1)\nprint(2)", eval.argsText)
        assertEquals("1\n2", eval.primaryText)
    }

    @Test
    fun fullCommandBashIsRawVerbatimMultiline() {
        val p = presentation("bash", """{"command":"ls  -la\n&& echo  hi"}""")
        assertEquals("ls  -la\n&& echo  hi", p.fullCommand)
        // Collapsed line stays whitespace-collapsed (distinct source).
        assertEquals("ls -la && echo hi", p.collapsedInput)
    }

    @Test
    fun fullCommandEvalPrefersCodeThenCommandArg() {
        assertEquals(
            "x = 1\nprint(x)",
            presentation("eval", """{"language":"py","code":"x = 1\nprint(x)"}""").fullCommand,
        )
        assertEquals(
            "y = 2",
            presentation("eval", """{"language":"py","command":"y = 2"}""").fullCommand,
        )
        assertEquals("", presentation("read", """{"path":"x.kt"}""").fullCommand)
    }

    @Test
    fun readBodyLineFromOffsetAndLimit() {
        val output = (1..105).joinToString("\n") { "line $it" }
        val p = presentation("read", """{"path":"src/Foo.kt","offset":1239,"limit":105}""", output = output)
        assertEquals("src/Foo.kt:1239-1343", p.readBodyLine)
    }

    @Test
    fun readBodyLineClampsLimitToActualLinesAndOffsetOnlyUsesCount() {
        val clamped = presentation(
            "read", """{"path":"x.kt","offset":5,"limit":10}""", output = "a\nb\nc",
        )
        assertEquals("x.kt:5-7", clamped.readBodyLine)
        val offsetOnly = presentation("read", """{"path":"x.kt","offset":5}""", output = "a\nb\nc")
        assertEquals("x.kt:5-7", offsetOnly.readBodyLine)
    }

    @Test
    fun readBodyLineNegativeOffsetUsesTailSelector() {
        // Returned window has 3 lines, but the file may have many
        // more: the absolute start is unknowable, so the tail
        // selector form is rendered verbatim, never start=1.
        val p = presentation(
            "read", """{"path":"x.kt","offset":-3}""", output = "a\nb\nc",
        )
        assertEquals("x.kt:-3", p.readBodyLine)
    }

    @Test
    fun readBodyLineOmitsRangeWhenUnknown() {
        val p = presentation("read", """{"path":"src/Foo.kt"}""", output = "one\ntwo")
        assertEquals("src/Foo.kt", p.readBodyLine)
        // Numbered body lines without offset/limit args: still no
        // inferred range digits or colon (user QA).
        val numbered = presentation("read", """{"path":"src/Foo.kt"}""", output = "1|one\n2|two")
        assertEquals("src/Foo.kt", numbered.readBodyLine)
        assertEquals("", presentation("bash", """{"command":"ls"}""").readBodyLine)
    }

    @Test
    fun payloadApplyPatchOnlyWhenNoDiffSynthesized() {
        val noDiff = presentation("apply_patch", """{"input":"*** Begin Patch\n*** End Patch"}""", output = "ok")
        assertEquals("*** Begin Patch\n*** End Patch", noDiff.argsText)
        val withDiff = presentation(
            "apply_patch",
            """{"input":"*** Begin Patch\n*** End Patch"}""",
            detailsJson = """{"diff":"+1|added"}""",
        )
        assertEquals("", withDiff.argsText)
        assertEquals(1, withDiff.diffLines?.size)
    }

    @Test
    fun editHashlineInputResolvesSnapshotHeaderPathAndShowsDetailsDiff() {
        val p = presentation(
            "edit",
            """{"input":"[src/Foo.kt#1A2B]\nCUT 1.=1"}""",
            detailsJson = """{"path":"src/Foo.kt","diff":"-1|old\n+1|new","mode":"hashline"}""",
        )
        assertEquals("Edit", p.headerName)
        assertEquals("src/Foo.kt", p.collapsedInput)
        assertEquals("Edit src/Foo.kt +1/-1", p.header)
        assertEquals(listOf("old", "new"), p.diffLines.orEmpty().map { it.text })
    }

    @Test
    fun applyPatchSuccessStripsOkLinesButKeepsPerFileDiffAndRawOutput() {
        val p = presentation(
            "apply_patch",
            """{"input":"*** Begin Patch\n*** Add File: src/A.kt\n+new line\n*** End Patch"}""",
            output = "add src/A.kt: ok",
            detailsJson = """{"diff":"src/A.kt\n+1|new line","perFileResults":[{"path":"src/A.kt","diff":"+1|new line"}],"applied":["src/A.kt"],"failed":[]}""",
        )
        assertFalse(p.primaryText.contains("add src/A.kt: ok"))
        assertEquals("add src/A.kt: ok", p.outputText)
        assertEquals(listOf("new line"), p.editFiles.single().diffLines?.map { it.text })
        assertTrue(p.diffLines.orEmpty().any { it.text == "new line" && it.kind == DiffKind.Added })
        // A failed patch keeps every output line verbatim.
        val failed = buildToolPresentation(
            ToolRun(
                id = "ap2", name = "apply_patch", args = """{"input":"x"}""",
                output = "add src/A.kt: ok\ndelete src/B.kt: permission denied",
                running = false, isError = true,
                detailsJson = """{"failed":["src/B.kt"]}""",
            ),
        )
        assertTrue(failed.primaryText.contains("add src/A.kt: ok"))
        assertTrue(failed.primaryText.contains("delete src/B.kt: permission denied"))
    }

    @Test
    fun payloadReadOffsetHiddenFromHeaderAndPayload() {
        val p = presentation("read", """{"path":"x.kt","offset":5}""")
        assertEquals("", p.argsText)
        assertEquals(emptyList<String>(), p.factsLines)
    }
    // ---- shouldShowExpandedTarget / visibleVerbatimLines ----

    @Test
    fun expandedTargetHiddenForReadBashShellEvenWhenTruncated() {
        val bash = presentation("bash", """{"command":"ls -la"}""")
        assertEquals("ls -la", bash.targetLine)
        assertEquals(false, shouldShowExpandedTarget(bash, isShell = true))
        assertEquals(false, shouldShowExpandedTarget(bash, isShell = false, toolName = "bash"))
        assertEquals(false, shouldShowExpandedTarget(bash, isShell = false, toolName = "shell"))
        val read = presentation("read", """{"path":"x.kt"}""")
        assertEquals(false, shouldShowExpandedTarget(read, isShell = false, toolName = "read"))
        val longRead = presentation("read", """{"path":"${"a".repeat(60)}.kt"}""")
        assertEquals(false, shouldShowExpandedTarget(longRead, isShell = false, toolName = "read"))
        val longBash = presentation("bash", """{"command":"${"x".repeat(80)}"}""")
        assertEquals(false, shouldShowExpandedTarget(longBash, isShell = true, toolName = "bash"))
    }

    @Test
    fun expandedTargetSuppressedWhenHeaderSegmentsShowTarget() {
        val glob = presentation("glob", """{"pattern":"*.kt","path":"src"}""")
        assertEquals("*.kt in src", glob.targetLine)
        assertEquals(false, shouldShowExpandedTarget(glob, isShell = false, toolName = "glob"))
        val astGrep = presentation("ast_grep", """{"pat":"x","path":"src"}""")
        assertEquals("x in src", astGrep.targetLine)
        assertEquals(false, shouldShowExpandedTarget(astGrep, isShell = false, toolName = "ast_grep"))
        val astEdit = presentation("ast_edit", """{"paths":["a.kt","b.kt"]}""")
        assertEquals("a.kt; b.kt", astEdit.targetLine)
        assertEquals(false, shouldShowExpandedTarget(astEdit, isShell = false, toolName = "ast_edit"))
        val blank = presentation("think", """{"thoughts":"hi"}""")
        assertEquals(false, shouldShowExpandedTarget(blank, isShell = false, toolName = "think"))
        // A contributing segment clipped by middle-truncation still shows it.
        val longPath = "src/" + "a".repeat(60) + ".kt"
        val longEdit = presentation("edit", """{"path":"$longPath"}""")
        assertEquals(true, shouldShowExpandedTarget(longEdit, isShell = false, toolName = "edit"))
    }

    @Test
    fun expandedTargetSuppressedForBlankHeaderAskAndTodo() {
        val ask = presentation("ask", """{"question":"${"q".repeat(80)}?"}""")
        assertEquals(false, shouldShowExpandedTarget(ask, isShell = false, toolName = "ask"))
        val todo = presentation("todo", """{"op":"append","items":[{"content":"xx"}]}""")
        assertEquals(false, shouldShowExpandedTarget(todo, isShell = false, toolName = "todo"))
    }

    @Test
    fun grepSkippedSegmentComesFromDetailsNotOutputText() {
        // Details-derived skipped count renders even with empty output.
        val fromDetails = presentation(
            "grep",
            """{"pattern":"foo","path":"src"}""",
            output = "",
            detailsJson = """{"matches":2,"matchingFiles":1,"skippedUnreadable":3}""",
        )
        assertEquals(listOf("foo in src", "2", "3 skipped"), fromDetails.headerSegments)
        // Output trailers no longer produce a skipped segment on their own.
        val outputOnly = presentation(
            "grep",
            """{"pattern":"foo","path":"src"}""",
            output = "src/A.kt:1: hit\n[2 file(s) skipped: unreadable]\nSkipped missing paths: a.kt, b.kt",
        )
        assertFalse(outputOnly.headerSegments.any { it.endsWith("skipped") })
        // Zero/absent details field stays omitted.
        val zero = presentation(
            "grep",
            """{"pattern":"foo"}""",
            detailsJson = """{"matches":1,"skippedUnreadable":0}""",
        )
        assertEquals(listOf("foo", "1"), zero.headerSegments)
    }

    @Test
    fun grepHeaderReadsTotalMatchesAndOutputTruncatedAliases() {
        val p = presentation(
            "grep",
            """{"pattern":"foo","path":"src"}""",
            detailsJson = """{"totalMatches":7,"limitReached":false,"outputTruncated":true}""",
        )
        assertEquals(listOf("foo in src", "7+"), p.headerSegments)
    }

    @Test
    fun buildToolWarningsCoversSources() {
        val read = buildToolWarnings(
            "read",
            parseToolJsonObject("""{"notes":["a","b"],"warnings":["w"]}"""),
        )
        assertEquals(1, read.badgeCount)
        assertEquals(listOf("w", "a", "b"), read.lines)
        val readNotesOnly = buildToolWarnings("read", parseToolJsonObject("""{"notes":["a","b"]}"""))
        assertEquals(0, readNotesOnly.badgeCount)
        assertEquals(listOf("a", "b"), readNotesOnly.lines)
        val readWarningsOnly = buildToolWarnings(
            "read",
            parseToolJsonObject("""{"warnings":["w1","w2"]}"""),
        )
        assertEquals(2, readWarningsOnly.badgeCount)
        assertEquals(listOf("w1", "w2"), readWarningsOnly.lines)

        val grep = buildToolWarnings(
            "grep",
            parseToolJsonObject("""{"skippedUnreadable":2,"oversizedFiles":1,"limitReached":true}"""),
        )
        assertEquals(3, grep.badgeCount)
        assertTrue(grep.isTruncated)

        val ast = buildToolWarnings(
            "ast_grep",
            parseToolJsonObject("""{"parseErrorsTotal":4,"limitReached":true}"""),
        )
        assertEquals(4, ast.badgeCount)

        val edit = buildToolWarnings(
            "edit",
            parseToolJsonObject("""{"perFileResults":[{"path":"a","warnings":["w1"]},{"path":"b"}]}"""),
        )
        assertEquals(1, edit.badgeCount)
        assertEquals(listOf("w1"), edit.lines)

        val write = buildToolWarnings(
            "write",
            parseToolJsonObject("""{"warnings":["new syntax error"]}"""),
        )
        assertEquals(1, write.badgeCount)
        assertEquals(listOf("new syntax error"), write.lines)

        val writePerFile = buildToolWarnings(
            "write",
            parseToolJsonObject("""{"perFileResults":[{"path":"a","warnings":["w1","w2"]}]}"""),
        )
        assertEquals(2, writePerFile.badgeCount)
        assertEquals(listOf("w1", "w2"), writePerFile.lines)
    }

    @Test
    fun globWarningsDistinguishLimitOverflowFromByteBounding() {
        val legacy = buildToolWarnings("glob", parseToolJsonObject("""{"count":200,"limit":200}"""))
        assertTrue(legacy.isTruncated)
        val byteElided = buildToolWarnings(
            "glob",
            parseToolJsonObject("""{"count":41,"limit":200,"total":200,"truncated":true,"limitReached":false}"""),
        )
        assertTrue(byteElided.isTruncated)
        assertEquals(listOf("output truncated"), byteElided.lines)
        val limitHit = buildToolWarnings(
            "glob",
            parseToolJsonObject("""{"count":1,"limit":200,"total":1,"truncated":false,"limitReached":true}"""),
        )
        assertTrue(limitHit.isTruncated)
        assertEquals(listOf("limit reached (1)"), limitHit.lines)
        val exactFill = buildToolWarnings(
            "glob",
            parseToolJsonObject("""{"count":200,"limit":200,"total":200,"truncated":false,"limitReached":false}"""),
        )
        assertFalse(exactFill.isTruncated)
        assertEquals(emptyList<String>(), exactFill.lines)
    }

    @Test
    fun taskHeaderShowsGenericSubagentTitleAndShortPrompt() {
        // Title is always the generic word: the concrete type
        // (Explorer/Reviewer) lives only in the right-side meta pill.
        assertEquals("Subagent", toolDisplayName("task"))
        val explorer = presentation(
            "task",
            """{"agent_type":"explorer","prompt":"find the parser"}""",
            output = "Report",
        )
        assertEquals("Subagent", explorer.headerName)
        assertEquals(listOf("find the parser"), explorer.headerSegments)
        assertEquals("Subagent find the parser", explorer.header)
        assertEquals("find the parser", explorer.collapsedInput)
        assertEquals(emptyList<String>(), explorer.factsLines)

        val reviewer = presentation(
            "task",
            """{"agent_type":"Reviewer","prompt":"review\n the   diff"}""",
        )
        assertEquals("Subagent", reviewer.headerName)
        assertEquals(listOf("review the diff"), reviewer.headerSegments)

        val longPrompt = "a".repeat(80)
        val truncated = presentation(
            "task",
            """{"agent_type":"explorer","prompt":"$longPrompt"}""",
        )
        assertEquals(listOf("a".repeat(51) + "…"), truncated.headerSegments)

        val unknownRole = presentation("task", """{"prompt":"no role"}""")
        assertEquals("Subagent", unknownRole.headerName)
        assertEquals(listOf("no role"), unknownRole.headerSegments)
    }

    // ---- memory projection: structured rows, no raw ids/JSON ----

    @Test
    fun memoryRecallOutputProjectsStructuredRowsWithoutIds() {
        val uuid = "3f8a2c1e-1234-4abc-9def-0123456789ab"
        val p = presentation(
            "recall",
            """{"query":"parser"}""",
            output = "Found 2 memories:\n" +
                "- [$uuid] [project] Parser lives in src/Parser.kt\n" +
                "  context: user asked about parsing\n" +
                "- [other-id] [global] Prefer typed errors",
        )
        val display = p.memoryDisplay
        assertEquals("Found 2 memories:", display?.headline)
        assertEquals(2, display?.items?.size)
        assertEquals("project", display?.items?.firstOrNull()?.scope)
        assertEquals("Parser lives in src/Parser.kt", display?.items?.firstOrNull()?.body)
        assertEquals("user asked about parsing", display?.items?.firstOrNull()?.context)
        assertEquals("global", display?.items?.getOrNull(1)?.scope)
        assertEquals("Prefer typed errors", display?.items?.getOrNull(1)?.body)
        assertFalse(p.header.contains(uuid))
        assertFalse(p.primaryText.contains(uuid))
        assertFalse(p.primaryText.contains("other-id"))
        assertTrue(p.factsLines.none { it.contains(uuid) })
        assertEquals(
            "Found 2 memories:\n" +
                "- [project] Parser lives in src/Parser.kt\n" +
                "  context: user asked about parsing\n" +
                "- [global] Prefer typed errors",
            p.primaryText,
        )
        assertEquals(listOf("parser"), p.headerSegments)
    }

    @Test
    fun memoryReflectOutputProjectsStructuredRows() {
        val p = presentation(
            "reflect",
            """{"query":"what do I know"}""",
            output = "Based on recalled memories:\n\n- [id-1] [user] Likes dark mode\n  context: theme prefs",
        )
        assertEquals("Based on recalled memories:", p.memoryDisplay?.headline)
        assertEquals(1, p.memoryDisplay?.items?.size)
        assertEquals("user", p.memoryDisplay?.items?.firstOrNull()?.scope)
        assertEquals("Likes dark mode", p.memoryDisplay?.items?.firstOrNull()?.body)
        assertEquals("theme prefs", p.memoryDisplay?.items?.firstOrNull()?.context)
        assertFalse(p.primaryText.contains("id-1"))
    }

    @Test
    fun memoryNoHitsProjectsHeadlineOnly() {
        val p = presentation(
            "recall",
            """{"query":"nothing"}""",
            output = "No relevant memories found.",
        )
        assertEquals("No relevant memories found.", p.memoryDisplay?.headline)
        assertEquals(emptyList<MemoryItemDisplay>(), p.memoryDisplay?.items)
        assertEquals("No relevant memories found.", p.primaryText)
    }

    @Test
    fun memoryRetainItemsArgsProjectWithoutJsonLeak() {
        val p = presentation(
            "retain",
            """{"items":[{"content":"remember this","context":"why it matters"},{"content":"second fact"}]}""",
            output = "2 memories stored.",
        )
        assertEquals("2 memories stored.", p.memoryDisplay?.headline)
        assertEquals(2, p.memoryDisplay?.items?.size)
        assertEquals("remember this", p.memoryDisplay?.items?.firstOrNull()?.body)
        assertEquals("why it matters", p.memoryDisplay?.items?.firstOrNull()?.context)
        assertEquals("second fact", p.memoryDisplay?.items?.getOrNull(1)?.body)
        assertEquals("", p.collapsedInput)
        assertFalse(p.header.contains("items"))
        assertFalse(p.header.contains("content"))
        assertFalse(p.primaryText.contains("{"))
        assertTrue(p.factsLines.none { it.contains("remember this") })
        assertEquals(
            "2 memories stored.\n- remember this\n  context: why it matters\n- second fact",
            p.primaryText,
        )
    }

    @Test
    fun memoryEditProjectsOpAndContentWithoutIds() {
        val uuid = "3f8a2c1e-1234-4abc-9def-0123456789ab"
        val p = presentation(
            "memory_edit",
            """{"op":"update","id":"$uuid","content":"new body text"}""",
            output = "Memory $uuid updated.",
        )
        assertEquals("Memory updated.", p.memoryDisplay?.headline)
        assertEquals(1, p.memoryDisplay?.items?.size)
        assertEquals("new body text", p.memoryDisplay?.items?.firstOrNull()?.body)
        assertEquals("update", p.memoryDisplay?.items?.firstOrNull()?.state)
        assertFalse(p.header.contains(uuid))
        assertFalse(p.primaryText.contains(uuid))
        assertTrue(p.factsLines.none { it.contains(uuid) || it.contains("new body") })
        assertEquals("Memory updated.\n- new body text", p.primaryText)
    }

    @Test
    fun memoryUnparseablePayloadsFallBackToRawText() {
        val rawOutput = "something else\n- not a memory row"
        val unparseable = presentation("recall", """{"query":"q"}""", output = rawOutput)
        assertNull(unparseable.memoryDisplay)
        assertEquals(rawOutput, unparseable.primaryText)

        val malformedItems = presentation(
            "retain",
            """{"items":[{"context":"only context"}]}""",
            output = "1 memory stored.",
        )
        assertNull(malformedItems.memoryDisplay)
        assertEquals("1 memory stored.", malformedItems.primaryText)
    }

    @Test
    fun streamingTaskArgsPreviewStillCarriesRoleAndPrompt() {
        val streaming = buildToolPresentation(
            ToolRun(
                id = "task-1",
                name = "task",
                args = "",
                argsPreview = """{"agent_type":"explorer","prompt":"find the par""",
                running = true,
            ),
        )
        assertEquals("Subagent", streaming.headerName)
        assertEquals("find the par", streaming.collapsedInput)
    }

    @Test
    fun warnFooterLinesCapsAtTwoPlusRemainder() {
        val w = ToolWarnings(badgeCount = 5, lines = listOf("1", "2", "3", "4", "5"))
        assertEquals(listOf("1", "2 +3"), warnFooterLines(w))
        assertEquals(listOf("1"), warnFooterLines(ToolWarnings(lines = listOf("1"))))
    }

    @Test
    fun astGrepHeaderStaysOneTokenEvenWithDetailsCounts() {
        // Cards+Cleanup (package 4): header keeps the single value
        // token; limitReached surfaces via the warnings channel
        // (isTruncated), not a garbled "0" slot3 token.
        val p = presentation(
            "ast_grep",
            """{"pat":"x","path":"src"}""",
            output = "*1|hit",
            detailsJson = """{"totalMatches":12,"matchesReturned":5,"limitReached":true}""",
        )
        assertEquals(listOf("x in src"), p.headerSegments)
        assertEquals("AST grep x in src", p.header)
        assertTrue(p.warnings.isTruncated)
    }

    @Test
    fun shellCommandPopulatesInputText() {
        val p = presentation("shell", """{"command":"echo shell"}""")
        assertEquals("echo shell", p.inputText)
        assertEquals("echo shell", p.fullCommand)
    }

    @Test
    fun webSearchSourcesParseFromDetailsAndSkipMalformedEntries() {
        val p = presentation(
            "web_search",
            """{"query":"rust"}""",
            output = "[1] Rust\n    https://rust-lang.org",
            detailsJson = """
                {"count":2,"sources":[
                    {"title":"Rust","url":"https://rust-lang.org","snippet":"A language"},
                    {"url":"https://example.com/no-title"},
                    {"title":"missing url"},
                    {"title":"  ","url":"  https://trimmed.example  ","snippet":"  "},
                    "not-an-object"
                ]}
            """.trimIndent(),
        )
        assertEquals(
            listOf(
                WebSource("Rust", "https://rust-lang.org", "A language"),
                WebSource("https://example.com/no-title", "https://example.com/no-title", ""),
                WebSource("https://trimmed.example", "https://trimmed.example", ""),
            ),
            p.sources,
        )
        assertEquals(listOf("rust", "2"), p.headerSegments)
        // Absent or non-array details.sources → empty list and text fallback.
        val none = presentation("web_search", """{"query":"rust"}""", output = "[1] Rust")
        assertEquals(emptyList<WebSource>(), none.sources)
        assertEquals(listOf("rust", "1"), none.headerSegments)
        // Header count falls back to the structured array length.
        val arrayOnly = presentation(
            "web_search",
            """{"query":"rust"}""",
            detailsJson = """{"sources":[{"title":"A","url":"https://a.example","snippet":"s"}]}""",
        )
        assertEquals(listOf("rust", "1"), arrayOnly.headerSegments)
    }

    @Test
    fun grepTechnicalHostNoticesStrippedFromBodyAndTrailer() {
        val output = "src/a.kt:1: foo\n" + listOf(
            "[2 file(s) skipped: unreadable]",
            "[searched first 4 MiB of oversized file; 1 file(s)]",
            "[Search limit reached: 2000 files scanned; scan truncated]",
            "[3 file(s) capped at 20 result lines; narrow pattern/path or paginate with skip]",
            "[grep output truncated]",
            "[grep timeout: returning partial results]",
            "Skipped missing paths: a.kt, b.kt",
        ).joinToString("\n")
        val p = presentation(
            "grep",
            """{"pattern":"foo","path":"src"}""",
            output = output,
            detailsJson = """{"matches":1,"matchingFiles":1,"skippedUnreadable":4}""",
        )
        // Header surfaces the skipped count from engine details (never the
        // comment lines or output trailers).
        assertEquals(listOf("foo in src", "1", "4 skipped"), p.headerSegments)
        assertEquals(emptyList<String>(), p.grepTrailer)
        assertEquals("└─ src/a.kt\n   1: foo", p.primaryText)
        // No-match variants: technical notices only -> empty body.
        val limitOnly = presentation(
            "grep",
            """{"pattern":"foo"}""",
            output = "Search limit reached (2000 files scanned); scan truncated, more matching files may exist beyond this window\n[1 file(s) skipped: unreadable]",
        )
        assertEquals("", limitOnly.primaryText)
        val pastEnd = presentation(
            "grep",
            """{"pattern":"foo","skip":99}""",
            output = "No more results (4 files total; skip=99 is past the end)",
        )
        assertEquals("", pastEnd.primaryText)
        // Inline skip suffix keeps the user-facing no-match message.
        val inlineSkip = presentation(
            "grep",
            """{"pattern":"foo"}""",
            output = "No matches found (2 file(s) skipped: unreadable)",
        )
        assertEquals("No matches found", inlineSkip.primaryText)
    }

    @Test
    fun grepSingleFileHeaderIsHiddenOnlyWhenItMatchesSearchPath() {
        val p = presentation("grep", """{"pattern":"foo","path":"src/a.kt"}""", output = "src/a.kt:1: foo")
        assertEquals("src/a.kt", p.grepPath)
        assertTrue(shouldHideGrepGroupHeader(1, "src/a.kt", p.grepPath))
        assertTrue(shouldHideGrepGroupHeader(1, "./src/a.kt", p.grepPath))
        // Directory search or multiple groups keep the per-file headers.
        assertFalse(shouldHideGrepGroupHeader(1, "src/b.kt", p.grepPath))
        assertFalse(shouldHideGrepGroupHeader(2, "src/a.kt", p.grepPath))
        assertFalse(shouldHideGrepGroupHeader(1, "src/a.kt", null))
        // "." is treated as no explicit path.
        val defaultPath = presentation("grep", """{"pattern":"foo","path":"."}""", output = "src/a.kt:1: foo")
        assertEquals(null, defaultPath.grepPath)
        // Single-file ast_grep groups under "" and hides the blank header.
        assertTrue(shouldHideGrepGroupHeader(1, "", "src/a.kt"))
    }

    @Test
    fun astGrepGroupsGroupedOutputWithMetaAndParseTrailer() {
        val output = "src/A.kt:\n*10|first\n 11|second line\n  meta: X=1\n\n" +
            "src/B.kt:\n*3|other\n\nResult limit reached; narrow path or increase limit.\n\n" +
            "Parse issues:\n- src/C.kt: parse error (syntax tree contains error nodes)"
        val parsed = astGrepGroupsOf(output)
        assertEquals(
            listOf(
                GrepFileGroup(
                    "src/A.kt",
                    listOf(GrepMatch("10", "*", "first"), GrepMatch("11", " ", "second line")),
                ),
                GrepFileGroup("src/B.kt", listOf(GrepMatch("3", "*", "other"))),
            ),
            parsed.groups,
        )
        assertEquals(
            listOf(
                "  meta: X=1",
                "Result limit reached; narrow path or increase limit.",
                "Parse issues:",
                "- src/C.kt: parse error (syntax tree contains error nodes)",
            ),
            parsed.trailer,
        )
        // Single-file output has no header: matches group under "".
        val single = astGrepGroupsOf("*1|only\n 2|cont")
        assertEquals(
            listOf(GrepFileGroup("", listOf(GrepMatch("1", "*", "only"), GrepMatch("2", " ", "cont")))),
            single.groups,
        )
        assertEquals(emptyList<String>(), single.trailer)
        // Presentation populates the shared grep slots; query stays null.
        val p = presentation("ast_grep", """{"pat":"foo","path":"src"}""", output = output)
        assertEquals(parsed.groups, p.grepGroups)
        assertEquals(parsed.trailer, p.grepTrailer)
        assertEquals(null, p.grepQuery)
        assertEquals("src", p.grepPath)
        // A parse-issues block for one root must not swallow later roots.
        val multiRoot = "src/Bad.kt:\n*1|bad\nParse issues:\n- src/Bad.kt: parse error\n" +
            "src/Good.kt:\n*7|good"
        val multiParsed = astGrepGroupsOf(multiRoot)
        assertEquals(
            listOf(
                GrepFileGroup("src/Bad.kt", listOf(GrepMatch("1", "*", "bad"))),
                GrepFileGroup("src/Good.kt", listOf(GrepMatch("7", "*", "good"))),
            ),
            multiParsed.groups,
        )
        assertEquals(
            listOf("Parse issues:", "- src/Bad.kt: parse error"),
            multiParsed.trailer,
        )
    }

    @Test
    fun grepHeaderFallsBackToPathWhenPatternMissing() {
        val p = presentation("grep", """{"path":"src"}""")
        assertEquals(listOf("src"), p.headerSegments)
    }
    @Test
    fun globSentinelOutputHasNoCountSegment() {
        val p = presentation("glob", """{"pattern":"*.kt"}""", output = "No files found matching pattern")
        assertEquals(listOf("*.kt"), p.headerSegments)
    }

    @Test
    fun grepPatternContainingInIsNotSplitWhenArgsPresent() {
        val withPath = presentation("grep", """{"pattern":"a in b","path":"src"}""")
        assertEquals(listOf("a in b in src"), withPath.headerSegments)
        val dotPath = presentation("grep", """{"pattern":"foo","path":"."}""")
        assertEquals(listOf("foo"), dotPath.headerSegments)
        // Skipped segment from engine details; match count stays a
        // separate slot after the combined head.
        val skipped = presentation(
            "grep",
            """{"pattern":"foo","path":"src"}""",
            output = "src/a.kt:1: foo",
            detailsJson = """{"matches":1,"skippedUnreadable":2}""",
        )
        assertEquals(listOf("foo in src", "1", "2 skipped"), skipped.headerSegments)
        assertEquals("Grep foo in src 1 2 skipped", skipped.header)
    }

    @Test
    fun astEditHeaderIsPathAndBodyDiffersVisually() {
        val p = presentation(
            "ast_edit",
            """{"paths":["src/Foo.kt"]}""",
            output = "preview\n-3:old line\n+3:new line",
        )
        assertEquals("AST edit", p.headerName)
        assertEquals(listOf("src/Foo.kt"), p.headerSegments)
        assertEquals("AST edit src/Foo.kt +1/-1", p.header)
        assertEquals(
            listOf(
                DiffLine("old line", DiffKind.Removed, "3"),
                DiffLine("new line", DiffKind.Added, "3"),
            ),
            p.diffLines,
        )
        // The embedded plain diff lines are stripped from the body text
        // so the visual diff renders once, last.
        assertEquals("preview", p.primaryText)
    }

    @Test
    fun astEditParseIssueLinesAreNotDiffRowsAndStayInBody() {
        val p = presentation(
            "ast_edit",
            """{"paths":["src/Foo.kt"]}""",
            output = "preview\n-3:old line\n+3:new line\nParse issues:\n- Unexpected token at 3:5",
        )
        assertEquals("AST edit src/Foo.kt +1/-1", p.header)
        assertEquals(
            listOf(
                DiffLine("old line", DiffKind.Removed, "3"),
                DiffLine("new line", DiffKind.Added, "3"),
            ),
            p.diffLines,
        )
        assertTrue(p.primaryText.contains("Parse issues:"))
        assertTrue(p.primaryText.contains("- Unexpected token at 3:5"))
        assertTrue(p.primaryText.contains("preview"))
    }

    @Test
    fun askSingleCardShowsRawAnswerOnceWithoutEnginePrefix() {
        val raw = "User answers:\nq1: x"
        val p = presentation(
            "ask",
            """{"questions":[{"question":"A?","options":[{"label":"x","description":"dx"},{"label":"y"}]}]}""",
            output = raw,
        )
        // Single read-only card: questions with neutral options on
        // the raw fallback, then the answer once as a free line.
        assertEquals("A?\n- x: dx\n- y\n→ q1: x", p.primaryText)
        assertFalse(p.primaryText.contains("User selected"))
        assertFalse(p.primaryText.contains("User answers"))
        // Kept fields: raw verbatim + numbered answers (compat).
        assertEquals(raw, p.askRawOutput)
        assertEquals(listOf("1. q1: x"), p.askAnswers)
        assertEquals("A?", p.collapsedInput)
    }

    @Test
    fun askEmptyOutputFallsBackToQuestionsOnlyNoRawNoAnswers() {
        val p = presentation(
            "ask",
            """{"questions":[{"question":"A?","options":[{"label":"x"}]}]}""",
            output = "",
        )
        assertEquals("", p.askRawOutput)
        assertEquals("A?\n- x", p.primaryText)
        assertEquals(emptyList<String>(), p.askHints)
        assertEquals(emptyList<String>(), p.askAnswers)
        assertEquals("A?", p.collapsedInput)
    }

    @Test
    fun askCancelledSuppressesRawAndAnswersKeepsQuestions() {
        val p = buildToolPresentation(
            ToolRun(
                id = "k1",
                name = "ask",
                args = """{"questions":[{"question":"A?"}]}""",
                output = "cancelled: operation cancelled",
                running = false,
                isError = true,
                errorCode = "cancelled",
            ),
        )
        assertEquals("", p.askRawOutput)
        assertEquals("A?", p.primaryText)
        assertEquals(emptyList<String>(), p.askAnswers)
    }

    @Test
    fun askStructuredAnswersMarkSingleCard() {
        val raw = "raw engine text\nsecond line"
        val p = presentation(
            "ask",
            """{"questions":[{"question":"A?"}]}""",
            output = raw,
            detailsJson = """{"questions":[{"id":"q1"}],"answers":[{"id":"q1","selected_options":["Green"]}]}""",
        )
        assertEquals(raw, p.askRawOutput)
        assertEquals("A?\n✓ Green", p.primaryText)
        assertEquals(listOf("1. Green"), p.askAnswers)
    }

    @Test
    fun askSingleCardMarksSelectedShowsHintAndCustomOnce() {
        val p = presentation(
            "ask",
            """{"questions":[{"id":"q1","question":"Pick?","hint":"Choose carefully","options":[{"label":"A"},{"label":"B"}]}]}""",
            output = "User selected: A\nUser provided custom input: mine",
            detailsJson = """{"questions":[{"id":"q1"}],"answers":[{"id":"q1","selected_options":["A"],"custom_input":"mine"}]}""",
        )
        assertEquals(
            "Pick?\nChoose carefully\n✓ A\n○ B\n✓ Custom answer: mine",
            p.primaryText,
        )
        assertEquals(listOf("Choose carefully"), p.askHints)
        assertFalse(p.primaryText.contains("User selected"))
        assertFalse(p.primaryText.contains("User provided"))
    }

    @Test
    fun askAnswersStripEngineSelectedAndCustomPrefixes() {
        val tool = ToolRun(
            id = "a1", name = "ask", args = """{"questions":[{"question":"A?"}]}""",
            output = "User selected: Rust\nUser provided custom input: extra",
            running = false,
        )
        assertEquals(
            listOf("1. Rust\n✓ Custom answer: extra"),
            askAnswersOf(tool),
        )
    }

    @Test
    fun askHintRendersUnderQuestionWhenPresentOnly() {
        val withHint = presentation(
            "ask",
            """{"questions":[{"question":"A?","hint":"Think first","options":[{"label":"x"}]}]}""",
            output = "",
        )
        assertEquals("A?\nThink first\n- x", withHint.primaryText)
        assertEquals(listOf("Think first"), withHint.askHints)
        assertEquals(listOf("Think first"), askQuestionsOf(
            parseToolArgs("""{"questions":[{"question":"A?","hint":"Think first"}]}"""),
            ToolRun(id = "h", name = "ask", args = "{}", running = false),
        ).map { it.hint })
    }

    @Test
    fun todoCountsFromPhasesAndDisplayStripsTreeGlyphs() {
        val p = presentation(
            "todo",
            """{"op":"start","task":"x"}""",
            detailsJson = """{"phases":[{"name":"P","tasks":[{"content":"x","status":"in_progress"},{"content":"y","status":"pending"},{"content":"z","status":"completed"}]}]}""",
        )
        assertEquals(TodoCounts(active = 1, upcoming = 1, done = 1, inProgress = 1, blocked = 0, total = 3), p.todoCounts)
        assertEquals("z", todoDisplayLine("└─ ✓ z"))
        assertEquals(1, todoLineDepth("├─ ○ y"))
        assertEquals(0, todoLineDepth("I. P"))
        assertEquals("blocked", todoIconStatus("├─ ! blocked task", TodoLineState.InProgress))
        assertEquals("abandoned", todoIconStatus("├─ — dropped task", todoLineState("├─ — dropped task", emptySet())))
        assertEquals("blocked", todoIconStatus("task (blocked: waiting)", todoLineState("task (blocked: waiting)", emptySet())))
        assertEquals("completed", todoIconStatus("├─ ✓ task (blocked: earlier)", todoLineState("├─ ✓ task (blocked: earlier)", emptySet())))
        assertEquals(null, todoIconStatus("I. Phase (blocked upstream)", TodoLineState.Normal))
        assertEquals(null, todoIconStatus("I. Phase", TodoLineState.Normal))
        assertEquals("completed", todoIconStatus("├─ ● done task", TodoLineState.DoneJustNow))
        assertEquals("z2", todoDisplayLine("- [X] z2"))
    }

    @Test
    fun headerPartsUsesLocalizedCountLabels() {
        val tool = ToolRun(id = "c1", name = "read", args = "{}", running = false)
        val read = headerPartsPresentation(
            toolName = "read",
            displayName = "Read",
            args = null,
            tool = tool,
            collapsedInput = "x.kt",
            targetLine = "x.kt",
            outputText = "",
        )
        // Package 4: single read carries no NL meta segment.
        assertEquals(listOf("x.kt"), read.segments)
        val grep = headerPartsPresentation(
            toolName = "grep",
            displayName = "Grep",
            args = null,
            tool = tool,
            collapsedInput = "",
            targetLine = "",
            outputText = "",
            grepMatchCount = 3,
        )
        assertEquals(listOf("3"), grep.segments)
    }

    @Test
    fun visibleVerbatimLinesHeadKeepsFirstAndTailKeepsLast() {
        val lines = (1..50).map { "l$it" }
        val head = visibleVerbatimLines(lines)
        assertEquals(TOOL_INLINE_LINE_CAP, head.size)
        assertEquals("l1", head.first())
        assertEquals("l${TOOL_INLINE_LINE_CAP}", head.last())
        val tail = visibleVerbatimLines(lines, keepTail = true)
        assertEquals(TOOL_INLINE_LINE_CAP, tail.size)
        assertEquals("l${50 - TOOL_INLINE_LINE_CAP + 1}", tail.first())
        assertEquals("l50", tail.last())
        assertEquals(listOf("a", "b"), visibleVerbatimLines(listOf("a", "b"), keepTail = true))
    }

    // ---- diffDisplayRows ----

    private fun ctxRun(count: Int, offset: Int = 0): List<DiffLine> =
        (1..count).map { DiffLine(text = "c${offset + it}", kind = DiffKind.Context) }

    private fun rowTexts(rows: List<DiffDisplayRow>): List<String> = rows.map { row ->
        when (row) {
            is DiffDisplayRow.Line -> row.line.text
            is DiffDisplayRow.Gap -> "hidden:${row.hidden}"
        }
    }

    @Test
    fun diffDisplayRowsFoldsLongMiddleContextRun() {
        val lines = listOf(DiffLine("+new", DiffKind.Added)) + ctxRun(20) +
            listOf(DiffLine("-old", DiffKind.Removed))
        val rows = diffDisplayRows(lines)
        assertEquals(
            listOf("+new", "c1", "c2", "c3", "c4", "hidden:12", "c17", "c18", "c19", "c20", "-old"),
            rowTexts(rows),
        )
        assertEquals(0, (rows[5] as DiffDisplayRow.Gap).gapIndex)
    }

    @Test
    fun diffDisplayRowsKeepsShortContextRunsUnfolded() {
        val lines = listOf(DiffLine("+new", DiffKind.Added)) + ctxRun(8) +
            listOf(DiffLine("-old", DiffKind.Removed))
        val rows = diffDisplayRows(lines)
        assertEquals(10, rows.size)
        assertTrue(rows.none { it is DiffDisplayRow.Gap })
    }

    @Test
    fun diffDisplayRowsGapTapRevealsMoreLinesAndCapsAtRunEnd() {
        val lines = listOf(DiffLine("+new", DiffKind.Added)) + ctxRun(20) +
            listOf(DiffLine("-old", DiffKind.Removed))
        val partial = diffDisplayRows(lines, gapExpanded = mapOf(0 to 5))
        assertEquals(
            listOf("+new") + (1..9).map { "c$it" } + listOf("hidden:7") +
                listOf("c17", "c18", "c19", "c20", "-old"),
            rowTexts(partial),
        )
        val full = diffDisplayRows(lines, gapExpanded = mapOf(0 to 20))
        assertEquals(22, full.size)
        assertTrue(full.none { it is DiffDisplayRow.Gap })
    }

    @Test
    fun diffDisplayRowsLeadingAndTrailingRunsKeepChangeAdjacentSide() {
        val leading = ctxRun(12) + listOf(DiffLine("+new", DiffKind.Added))
        assertEquals(
            listOf("hidden:8", "c9", "c10", "c11", "c12", "+new"),
            rowTexts(diffDisplayRows(leading)),
        )
        val trailing = listOf(DiffLine("+new", DiffKind.Added)) + ctxRun(12)
        assertEquals(
            listOf("+new", "c1", "c2", "c3", "c4", "hidden:8"),
            rowTexts(diffDisplayRows(trailing)),
        )
    }

    @Test
    fun diffDisplayRowsFoldedGapPreservesSourceIndexAndDisplayNumber() {
        val lines = listOf(DiffLine("+new", DiffKind.Added, number = "40")) +
            (1..20).map { DiffLine("c$it", DiffKind.Context, number = it.toString()) } +
            listOf(DiffLine("-old", DiffKind.Removed, number = "39"))
        val numbers = diffLineNumbers(lines)
        val lineRows = diffDisplayRows(lines).filterIsInstance<DiffDisplayRow.Line>()
        // Folded c5..c16 stay hidden; kept rows keep original indexes.
        assertEquals(listOf(0, 1, 2, 3, 4, 17, 18, 19, 20, 21), lineRows.map { it.sourceIndex })
        val c17 = lineRows.first { it.line.text == "c17" }
        assertEquals(17, c17.sourceIndex)
        // Rendered-row counting would look up index 5 ("5"); source
        // indexing renders the real display number.
        assertEquals("17", diffRowDisplayNumber(c17, numbers))
        assertEquals("40", diffRowDisplayNumber(lineRows.first(), numbers))

        // Gap expansion reveals more rows without shifting indexes.
        val expanded = diffDisplayRows(lines, gapExpanded = mapOf(0 to 5))
            .filterIsInstance<DiffDisplayRow.Line>()
        assertEquals(
            listOf(0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 17, 18, 19, 20, 21),
            expanded.map { it.sourceIndex },
        )
        assertEquals("17", diffRowDisplayNumber(expanded.first { it.line.text == "c17" }, numbers))

        // Pure context run: indexes skip the hidden span.
        val pure = diffDisplayRows(ctxRun(20)).filterIsInstance<DiffDisplayRow.Line>()
        assertEquals(listOf(0, 1, 2, 3, 16, 17, 18, 19), pure.map { it.sourceIndex })

        // Short runs stay sequential.
        val short = diffDisplayRows(
            listOf(DiffLine("+new", DiffKind.Added)) + ctxRun(8) +
                listOf(DiffLine("-old", DiffKind.Removed)),
        ).filterIsInstance<DiffDisplayRow.Line>()
        assertEquals((0..9).toList(), short.map { it.sourceIndex })
    }

    @Test
    fun diffGutterDigitsUsesWidestNumberWithTwoDigitMinimum() {
        assertEquals(2, diffGutterDigits(emptyList()))
        assertEquals(2, diffGutterDigits(listOf(DiffLine("a", DiffKind.Context))))
        assertEquals(2, diffGutterDigits(listOf(DiffLine("a", DiffKind.Context, number = "9"))))
        assertEquals(2, diffGutterDigits(listOf(DiffLine("a", DiffKind.Context, number = "42"))))
        assertEquals(5, diffGutterDigits(listOf(DiffLine("a", DiffKind.Context, number = "12345"))))
        // lineNumbers override wins over embedded numbers, both ways.
        val lines = listOf(
            DiffLine("a", DiffKind.Context, number = "12345"),
            DiffLine("b", DiffKind.Context, number = "7"),
        )
        assertEquals(2, diffGutterDigits(lines, listOf("7", "8")))
        assertEquals(5, diffGutterDigits(lines, listOf(null, "99999")))
        // Hunk headers never widen the gutter.
        val headerOnly = listOf(DiffLine("@@ -12345,1 +12345,1 @@", DiffKind.Context))
        assertEquals(2, diffGutterDigits(headerOnly, listOf("12345")))
    }

    // ---- elapsed labels: sub-second shown as ms ----

    @Test
    fun elapsedLabelsShowSubSecond() {
        // Settled labels come only from durationMs; the
        // finished-started span alone renders no label.
        val finished = ToolRun(
            id = "e1", name = "read", args = "{}", running = false,
            startedAt = 1_000L, finishedAt = 1_003L, durationMs = 3L,
        )
        assertEquals("3ms", toolElapsedLabel(finished))
        assertEquals("999ms", toolElapsedLabel(finished.copy(finishedAt = 1_999L, durationMs = 999L)))
        assertEquals(null, toolElapsedLabel(finished.copy(durationMs = null)))
        assertEquals(null, toolElapsedLabel(finished.copy(durationMs = 0L)))
        assertEquals("1s", toolElapsedLabel(finished.copy(durationMs = 1_000L)))
        assertEquals("2.5s", toolElapsedLabel(finished.copy(durationMs = 2_500L)))
        val running = finished.copy(running = true, finishedAt = null)
        assertEquals("0ms", runningElapsedLabel(running, nowMs = 1_000L))
        assertEquals("999ms", runningElapsedLabel(running, nowMs = 1_999L))
        assertEquals("1s", runningElapsedLabel(running, nowMs = 2_000L))
        assertEquals("1.5s", runningElapsedLabel(running, nowMs = 2_500L))
    }

    // ---- think tool header renders italic; other tools unchanged ----

    @Test
    fun toolTitleStyleItalicOnlyForThink() {
        val base = TextStyle(fontSize = androidx.compose.ui.unit.TextUnit.Unspecified)
        assertEquals(FontStyle.Italic, toolTitleStyle(base, "think").fontStyle)
        assertEquals(FontStyle.Italic, toolTitleStyle(base, "THINK").fontStyle)
        assertEquals(base, toolTitleStyle(base, "read"))
        assertEquals(base, toolTitleStyle(base, "thinking"))
        assertEquals(base, toolTitleStyle(base, ""))
    }

    // ---- ast_edit: single diff + staged chip gating ----

    @Test
    fun astEditStagedChipGating() {
        val stats = DiffStats(1, 0)
        val running = ToolRun(id = "a1", name = "ast_edit", args = "{}", running = true)
        assertTrue(isAstEditStaged(running))
        assertTrue(showsStagedDiffChip(true, stats))
        val staged = running.copy(running = false, detailsJson = """{"applied":false}""")
        assertTrue(isAstEditStaged(staged))
        assertTrue(showsStagedDiffChip(isAstEditStaged(staged), stats))
        val applied = staged.copy(detailsJson = """{"applied":["src/A.kt"]}""")
        assertFalse(isAstEditStaged(applied))
        assertFalse(showsStagedDiffChip(isAstEditStaged(applied), stats))
        assertFalse(showsStagedDiffChip(true, DiffStats(0, 0)))
        assertTrue(showsStagedDiffChip(true, DiffStats(0, 1)))
        assertFalse(showsStagedDiffChip(false, stats))
        assertFalse(isAstEditStaged(staged.copy(detailsJson = "")))
    }

    @Test
    fun astEditOutputDiffIsDedupedAgainstDetailsDiff() {
        val output = "Staged as a proposal - files NOT modified yet.\n\n" +
            "AST Edit: 1 replacement in 1 file\n\n" +
            "src/A.kt (1 replacement):\n-10:old line\n+11:new line"
        val p = presentation(
            "ast_edit",
            """{"ops":[{"pat":"old line","out":"new line"}],"paths":["src/A.kt"]}""",
            output = output,
            detailsJson = """{"applied":false,"diff":"src/A.kt\n-10|old line\n+11|new line"}""",
        )
        assertEquals(3, p.diffLines?.size)
        assertFalse(p.primaryText.contains("-10:old line"))
        assertFalse(p.primaryText.contains("+11:new line"))
        assertFalse(p.primaryText.contains("Staged as a proposal"))
        assertFalse(p.primaryText.contains("AST Edit: 1 replacement in 1 file"))
        assertFalse(p.primaryText.contains("src/A.kt (1 replacement):"))
    }

    @Test
    fun astEditStagedStripsInstructionAndLabelButKeepsParseIssues() {
        val output = "Staged as a proposal — files NOT modified yet. To apply: write a one-sentence reason to xd://resolve. To discard: write to xd://reject.\n\n" +
            "AST Edit: 1 replacement in 1 file\n\n" +
            "src/A.kt (1 replacement):\n-10:old line\n+11:new line\n\nParse issues:\n- Unexpected token at 3:5"
        val p = presentation(
            "ast_edit",
            """{"paths":["src/A.kt"]}""",
            output = output,
            detailsJson = """{"applied":false}""",
        )
        assertFalse(p.primaryText.contains("Staged as a proposal"))
        assertFalse(p.primaryText.contains("xd://resolve"))
        assertFalse(p.primaryText.contains("AST Edit: 1 replacement in 1 file"))
        assertFalse(p.primaryText.contains("src/A.kt (1 replacement):"))
        assertTrue(p.primaryText.contains("Parse issues:"))
        assertTrue(p.primaryText.contains("- Unexpected token at 3:5"))
        assertEquals(
            listOf(
                DiffLine("old line", DiffKind.Removed, "10"),
                DiffLine("new line", DiffKind.Added, "11"),
            ),
            p.diffLines,
        )
    }

    @Test
    fun stripEmbeddedDiffLinesDropsNumberedRendering() {
        val diff = listOf(
            DiffLine("old", DiffKind.Removed, "1"),
            DiffLine("new", DiffKind.Added, "1"),
        )
        assertEquals("keep me", stripEmbeddedDiffLines("-1|old\nkeep me\n+1|new", diff))
        assertEquals("plain text", stripEmbeddedDiffLines("plain text", diff))
    }

    @Test
    fun hunkEllipsisIsParsedAsContextAndDeduped() {
        val diff = detailsDiffLines("""{"diff":" 4|old\n…\n 7|new"}""")!!
        assertEquals(DiffLine("…", DiffKind.Context, null), diff[1])
        assertEquals("keep me", stripEmbeddedDiffLines(" 4|old\n…\n 7|new\nkeep me", diff))
        assertEquals(
            listOf(
                DiffLine("a", DiffKind.Removed, "1"),
                DiffLine("…", DiffKind.Context, null),
                DiffLine("b", DiffKind.Added, "3"),
            ),
            astEditDiffLines("", "src/A.kt (1 replacement):\n-1:a\n…\n+3:b"),
        )
    }

    // ---- todo expanded: progress-only rows hidden ----

    @Test
    fun todoExpandedPhaseHeaderDropsProgressCounter() {
        val p = presentation(
            "todo",
            """{"op":"start","task":"ship it","phase":"P"}""",
            detailsJson = """{"op":"start","phases":[{"name":"P","tasks":[{"content":"ship it","status":"in_progress"},{"content":"later","status":"pending"}]}]}""",
        )
        assertTrue(p.primaryText.contains("I. P"))
        assertFalse(p.primaryText.contains("| 0/2"))
        assertTrue(p.primaryText.contains("ship it"))
    }

    @Test
    fun todoRawBodyHidesProgressOnlyLines() {
        val raw = "Remaining items (1):\n" +
            "  - ship it [in_progress] (P)\n" +
            "Overall: 1/3 done, 1 open.\n" +
            "Active phase 1/1 \"P\" (1/3).\n" +
            "Todo 1/3\n" +
            "  P:\n" +
            "    - [ ] ship it"
        val p = presentation("todo", """{"op":"start","task":"ship it"}""", output = raw)
        assertFalse(p.primaryText.contains("Overall:"))
        assertFalse(p.primaryText.contains("Active phase"))
        assertFalse(p.primaryText.contains("Remaining items"))
        assertFalse(p.primaryText.contains("Todo 1/3"))
        assertTrue(p.primaryText.contains("ship it"))
        assertFalse(p.primaryText.contains("[in_progress]"))
        assertEquals(TodoCounts(active = 0, upcoming = 1, done = 0, inProgress = 0, blocked = 0, total = 1), p.todoCounts)
    }

    @Test
    fun todoCompletedTasksInDetailsOverridesArgsTarget() {
        val p = presentation(
            "todo",
            """{"op":"done","task":"ship it"}""",
            output = "  - [X] old task\n  - [X] ship it",
            detailsJson = """{"completedTasks":[{"content":"old task"}]}""",
        )
        assertEquals(setOf("ship it"), p.todoBeforeDoneTitles)
    }

    @Test
    fun todoDoneWithPhasesButNoCompletedTasksRendersDoneBefore() {
        // `phases` present = authoritative snapshot; engines omit
        // `completedTasks` when no transition happened (re-done of an
        // already-completed task), so the args target must not enter
        // justNow: the line renders DoneBefore, not DoneJustNow.
        val p = presentation(
            "todo",
            """{"op":"done","task":"ship it"}""",
            detailsJson = """{"phases":[{"name":"P","tasks":[{"content":"ship it","status":"completed"}]}]}""",
        )
        assertEquals(setOf("ship it"), p.todoBeforeDoneTitles)
        assertEquals(
            TodoLineState.DoneBefore,
            todoLineState("└─ ✓ ship it", p.todoBeforeDoneTitles),
        )
    }

    @Test
    fun todoLineStateClassifiesStructuredAndRawItems() {
        // Empty before snapshot: completed lines are just-now, not dimmed.
        // In-progress ●/! and bracket active states; headers/error normal.
        val none = emptySet<String>()
        assertEquals(TodoLineState.DoneJustNow, todoLineState("├─ ✓ ship it", none))
        assertEquals(TodoLineState.DoneJustNow, todoLineState("└─ — dropped task", none))
        assertEquals(TodoLineState.InProgress, todoLineState("├─ ● ship it", none))
        assertEquals(TodoLineState.InProgress, todoLineState("├─ ! blocked task", none))
        assertEquals(TodoLineState.Pending, todoLineState("└─ ○ later task", none))
        assertEquals(TodoLineState.Normal, todoLineState("I. Phase one", none))
        assertEquals(TodoLineState.Normal, todoLineState("error: boom", none))
        assertEquals(TodoLineState.DoneJustNow, todoLineState("    - [X] done task", none))
        assertEquals(TodoLineState.DoneJustNow, todoLineState("    - [x] done task", none))
        assertEquals(TodoLineState.Pending, todoLineState("    - [ ] open task", none))
        assertEquals(TodoLineState.InProgress, todoLineState("    - [ ] current task (in progress)", none))
        assertEquals(TodoLineState.InProgress, todoLineState("    - [ ] stuck task (blocked: waiting)", none))
        assertEquals(TodoLineState.DoneJustNow, todoLineState("    - [ ] old task (dropped)", none))
        assertEquals(TodoLineState.Normal, todoLineState("  P:", none))
        assertEquals(TodoLineState.InProgress, todoLineState("  - ship it [in_progress] (P)", none))
        assertEquals(TodoLineState.Pending, todoLineState("  - later task [pending] (P)", none))
        assertEquals(TodoLineState.DoneJustNow, todoLineState("  - done task [completed] (P)", none))
        // With a before snapshot, previously-done lines are DoneBefore.
        assertEquals(TodoLineState.DoneBefore, todoLineState("├─ ✓ ship it", setOf("ship it")))
    }

    @Test
    fun todoLineStateJustNowBeforeInProgressPending() {
        val before = setOf("old task")
        assertEquals(TodoLineState.DoneJustNow, todoLineState("├─ ✓ ship it", before))
        assertEquals(TodoLineState.DoneBefore, todoLineState("├─ ✓ old task", before))
        assertEquals(TodoLineState.DoneJustNow, todoLineState("    - [X] ship it", before))
        assertEquals(TodoLineState.DoneBefore, todoLineState("    - [X] old task", before))
        assertEquals(TodoLineState.InProgress, todoLineState("├─ ● ship it", before))
        assertEquals(TodoLineState.InProgress, todoLineState("├─ ! ship it — waiting", before))
        assertEquals(TodoLineState.InProgress, todoLineState("  - ship it [in_progress] (P)", before))
        assertEquals(TodoLineState.Pending, todoLineState("└─ ○ later task", before))
        assertEquals(TodoLineState.Pending, todoLineState("  - later task [pending] (P)", before))
        assertEquals(TodoLineState.Normal, todoLineState("I. Phase one", before))
        assertEquals(TodoLineState.Normal, todoLineState("error: boom", before))
        assertTrue(isTodoErrorLine("error: boom"))
    }

    @Test
    fun todoBodyDedentedAndBeforeDoneDerivedFromCompletedTasks() {
        val raw = "  P:\n    - [X] old task\n    - [X] ship it\n    - [ ] later task"
        val p = presentation(
            "todo",
            """{"op":"done","task":"ship it"}""",
            output = raw,
        )
        assertEquals("- [X] old task", p.primaryText.lineSequence().firstOrNull { it.contains("old task") })
        assertEquals(setOf("old task"), p.todoBeforeDoneTitles)
        assertEquals("- [X] ship it", dedentTodoLines("    - [X] ship it"))
    }

    @Test
    fun headerFormatsPerTool() {
        // edit path
        val edit = presentation("edit", """{"path":"src/Foo.kt","oldText":"a","newText":"b"}""")
        assertEquals("Edit", edit.headerName)
        assertEquals(listOf("src/Foo.kt"), edit.headerSegments)
        assertEquals(" ", edit.headerFirstJoiner)
        assertEquals("Edit src/Foo.kt +1/-1", edit.header)
        // read single: path only (no NL meta, package 4); multi: names in
        // slot 2 (Value), count in slot 3 (Meta), no [doc] literal.
        val read1 = presentation("read", """{"path":"src/Foo.kt"}""", output = "content")
        assertEquals("Read", read1.headerName)
        assertEquals(listOf("src/Foo.kt"), read1.headerSegments)
        assertEquals("Read src/Foo.kt", read1.header)
        val read2 = presentation("read", """{"files":["a.kt","b.kt"]}""", output = "content")
        assertEquals(listOf("a.kt, b.kt", "2"), read2.headerSegments)
        assertEquals(
            listOf(HeaderTokenKind.Value, HeaderTokenKind.Meta),
            read2.headerTokens.map { it.kind },
        )
        assertEquals("Read a.kt, b.kt 2", read2.header)
        assertFalse(read2.header.contains("[doc]"))
        // glob: target in slot 2, count in slot 3
        val glob = presentation("glob", """{"pattern":"*.kt","path":"src"}""", output = "a.kt\nb.kt\n")
        assertEquals("Glob", glob.headerName)
        assertEquals(listOf("*.kt in src", "2"), glob.headerSegments)
        assertEquals("Glob *.kt in src 2", glob.header)
        val globNoCount = presentation("glob", """{"pattern":"*.kt"}""")
        assertEquals(listOf("*.kt"), globNoCount.headerSegments)
        // bash, no pipe
        val bash = presentation("bash", """{"command":"ls -la"}""", output = "x")
        assertEquals("Bash", bash.headerName)
        assertEquals(listOf("ls -la"), bash.headerSegments)
        assertEquals(" ", bash.headerFirstJoiner)
        assertEquals("Bash ls -la", bash.header)
        // grep / ast_grep
        val grep = presentation("grep", """{"pattern":"foo","path":"src"}""")
        assertEquals("Grep", grep.headerName)
        assertEquals(listOf("foo in src"), grep.headerSegments)
        val astGrep = presentation("ast_grep", """{"pat":"x","path":"src"}""")
        assertEquals("AST grep", astGrep.headerName)
        assertEquals(listOf("x in src"), astGrep.headerSegments)
        // eval: default py is hidden; non-default language lives in slot 3 facts
        assertEquals(
            emptyList<String>(),
            presentation("eval", """{"language":"py","title":"Run checks","code":"x"}""").headerSegments,
        )
        assertEquals(emptyList<String>(), presentation("eval", """{"language":"py","code":"x"}""").headerSegments)
        assertEquals(emptyList<String>(), presentation("eval", """{"language":"js","code":"x"}""").headerSegments)
        assertEquals(listOf("js"), presentation("eval", """{"language":"js","code":"x"}""").factsLines)
        // Note name only; web_search query
        val think = presentation("think", """{"thoughts":"hi"}""", output = "hi")
        assertEquals("Note", think.headerName)
        assertEquals(emptyList<String>(), think.headerSegments)
        assertEquals(listOf("kotlin coroutines"), presentation("web_search", """{"query":"kotlin coroutines"}""").headerSegments)
        // todo current item
        val todo = presentation(
            "todo",
            """{"op":"start","task":"ship it","phase":"P"}""",
            detailsJson = """{"phases":[{"name":"P","tasks":[{"content":"ship it","status":"in_progress"}]}]}""",
        )
        assertEquals("Todo", todo.headerName)
        assertEquals(emptyList<String>(), todo.headerSegments)
    }

    @Test
    fun findHeaderUsesQueryAndCountNotLimit() {
        val p = presentation(
            "find",
            """{"query":"needle","limit":20}""",
            output = "src/a.kt:1: needle",
            detailsJson = """{"count":7,"truncated":false}""",
        )
        assertEquals("Find", p.headerName)
        assertEquals(listOf("needle", "7"), p.headerSegments)
        assertEquals(
            listOf(HeaderTokenKind.Value, HeaderTokenKind.Meta),
            p.headerTokens.map { it.kind },
        )
        assertEquals("Find needle 7", p.header)
        assertEquals("needle", p.collapsedInput)
        assertFalse(p.header.contains("limit"))
        val truncated = presentation(
            "find",
            """{"query":"needle","limit":20}""",
            output = "src/a.kt:1: needle",
            detailsJson = """{"count":20,"truncated":true}""",
        )
        assertEquals(listOf("needle", "20+"), truncated.headerSegments)
    }

    @Test
    fun findHeaderFallsBackToNonBlankOutputLines() {
        val p = presentation(
            "find",
            """{"query":"needle"}""",
            output = "src/a.kt:1: needle\nsrc/b.kt:2: needle\n",
        )
        assertEquals(listOf("needle", "2"), p.headerSegments)
        val none = presentation(
            "find",
            """{"query":"needle"}""",
            output = "No matches for 'needle'",
        )
        assertEquals(listOf("needle", "0"), none.headerSegments)
    }

    @Test
    fun diffLineNumbersTrackHunkHeaders() {
        val lines = listOf(
            DiffLine("preamble", DiffKind.Context),
            DiffLine("@@ -10,3 +20,4 @@ fun f()", DiffKind.Context),
            DiffLine("ctx", DiffKind.Context),
            DiffLine("old", DiffKind.Removed),
            DiffLine("new", DiffKind.Added),
            DiffLine("@@ -30 +40 @@", DiffKind.Context),
            DiffLine("x", DiffKind.Added),
            DiffLine("y", DiffKind.Removed),
            DiffLine("z", DiffKind.Context),
            DiffLine("keep", DiffKind.Added, number = "99"),
            DiffLine("after", DiffKind.Added),
        )
        assertEquals(
            listOf(null, null, "20", "11", "21", null, "40", "30", "41", "99", "43"),
            diffLineNumbers(lines),
        )
        // Numbered content rows starting with @@ are data, not headers:
        // embedded number kept, counters untouched by header reset.
        val patchEdit = listOf(
            DiffLine("@@ -1,2 +3,4 @@", DiffKind.Context),
            DiffLine("@@ not a header", DiffKind.Added, number = "7"),
            DiffLine("next", DiffKind.Added),
        )
        assertEquals(listOf(null, "7", "4"), diffLineNumbers(patchEdit))
        assertFalse(isDiffHunkHeader(DiffLine("@@ -1 +2 @@", DiffKind.Added, number = "5")))
        assertTrue(isDiffHunkHeader(DiffLine("@@ -1 +2 @@", DiffKind.Context)))
    }

    @Test
    fun withoutWorkspaceRootStripsOnlyRootBoundary() {
        assertEquals("src/a.kt", "/ws/src/a.kt".withoutWorkspaceRoot("/ws"))
        assertEquals("/ws2/a", "/ws2/a".withoutWorkspaceRoot("/ws"))
        assertEquals("", "/ws".withoutWorkspaceRoot("/ws"))
        assertEquals("src/a.kt", "/ws/src/a.kt".withoutWorkspaceRoot("/ws/"))
        assertEquals("/ws/src/a.kt", "/ws/src/a.kt".withoutWorkspaceRoot(""))
        // Root "/" leaves the path unchanged (trimmed prefix is empty).
        assertEquals("/ws/src/a.kt", "/ws/src/a.kt".withoutWorkspaceRoot("/"))
        assertEquals("src/a.kt", "src/a.kt".withoutWorkspaceRoot("/ws"))
    }

    @Test
    fun todoDisplayTextStripsOnlyLeadingWorkspaceRoot() {
        assertEquals("src/task.kt do thing", todoDisplayText("/ws/src/task.kt do thing", "/ws"))
        assertEquals("src/task", todoDisplayText("└─ [ ] /ws/src/task", "/ws"))
        assertEquals("/ws2/src/task", todoDisplayText("/ws2/src/task", "/ws"))
        // Embedded (non-leading) root occurrences stay verbatim.
        assertEquals("fix /ws/src/a.kt today", todoDisplayText("fix /ws/src/a.kt today", "/ws"))
        assertEquals(" ", todoDisplayText("/ws", "/ws"))
    }
}
