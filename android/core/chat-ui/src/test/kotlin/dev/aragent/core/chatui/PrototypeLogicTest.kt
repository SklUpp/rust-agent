package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PrototypeLogicTest {

    private fun tool(
        id: String,
        name: String,
        args: String = "{}",
        output: String = "ok",
        running: Boolean = false,
        isError: Boolean = false,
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
        errorCode = errorCode,
        startedAt = startedAt,
        finishedAt = finishedAt,
        durationMs = durationMs,
    )

    // ---- turn digest ----

    @Test
    fun digestCountsStudiedChangedAndCommands() {
        val digest = summarizeTurnDigest(
            listOf(
                tool("1", "read", """{"path":"src/A.kt"}"""),
                tool("2", "read", """{"path":"src/B.kt"}"""),
                tool("3", "grep", """{"pattern":"TODO"}""", output = "src/A.kt:1: TODO"),
                tool(
                    "4", "edit",
                    """{"path":"src/Foo.kt","oldText":"a\nb","newText":"c"}""",
                ),
                tool("5", "bash", """{"command":"./gradlew test"}""", output = "FAIL", isError = true),
                tool("6", "bash", """{"command":"./gradlew test"}""", output = "OK"),
            ),
            durationMs = 65_000L,
        )
        assertEquals(6, digest.toolCount)
        assertEquals(65_000L, digest.durationMs)
        assertEquals(2, digest.readCount)
        assertEquals(1, digest.searchCount)
        assertEquals(listOf("src/Foo.kt"), digest.changedFiles)
        assertEquals(listOf("src/A.kt", "src/B.kt"), digest.studiedFiles)
        assertEquals(1, digest.added)
        assertEquals(2, digest.removed)
        assertEquals(1, digest.bashSucceeded)
        assertEquals(1, digest.bashFailed)
        assertEquals(1, digest.errorsFixed)
    }

    @Test
    fun digestCountsEvalSeparatelyFromBash() {
        val digest = summarizeTurnDigest(
            listOf(
                tool("1", "eval", """{"code":"print(1)","language":"python"}"""),
                tool("2", "eval", """{"code":"1/0","language":"python"}""", isError = true),
                tool("3", "todo", """{"op":"view"}"""),
            ),
        )
        assertEquals(3, digest.toolCount)
        assertEquals(1, digest.codeSucceeded)
        assertEquals(1, digest.codeFailed)
        assertEquals(0, digest.bashSucceeded)
        assertEquals(0, digest.bashFailed)
    }

    @Test
    fun digestDurationUsesExplicitDurationsNotSpan() {
        // Spans alone never produce a duration.
        val spanOnly = summarizeTurnDigest(
            listOf(
                tool("1", "read", startedAt = 1_000L, finishedAt = 2_500L),
                tool("2", "bash", startedAt = 3_000L, finishedAt = 4_000L),
            ),
        )
        assertNull(spanOnly.durationMs)
        assertEquals(null, turnPillLabelOf(spanOnly))
        // Without a caller duration, settled durationMs values sum
        // (1_500 + 1_000); the wall-clock span would be 3_000.
        val summed = summarizeTurnDigest(
            listOf(
                tool("1", "read", startedAt = 1_000L, finishedAt = 2_500L, durationMs = 1_500L),
                tool("2", "bash", startedAt = 3_000L, finishedAt = 4_000L, durationMs = 1_000L),
            ),
        )
        assertEquals(2_500L, summed.durationMs)
        assertEquals("2.5s", turnPillLabelOf(summed))
        // A caller-supplied duration wins over the settled sum.
        val withParam = summarizeTurnDigest(
            listOf(tool("1", "read", durationMs = 1_500L)),
            durationMs = 65_000L,
        )
        assertEquals(65_000L, withParam.durationMs)
        // Running tools never contribute their durationMs to the sum,
        // but keep isRunning semantics.
        val live = summarizeTurnDigest(
            listOf(
                tool("1", "read", durationMs = 1_000L),
                tool("2", "bash", running = true, durationMs = 9_999L),
            ),
        )
        assertTrue(live.isRunning)
        assertEquals(1_000L, live.durationMs)
        assertNull(turnPillLabelOf(live))
    }

    @Test
    fun digestErrorsFixedRequiresSameTargetSuccessAfterFailure() {
        val failing = tool("1", "bash", """{"command":"make test"}""", isError = true)
        val sameRetry = tool("2", "bash", """{"command":"make test"}""")
        val otherSuccess = tool("3", "bash", """{"command":"make lint"}""")
        assertEquals(1, summarizeTurnDigest(listOf(failing, sameRetry)).errorsFixed)
        // Jump targets are the failures actually matched by a same-target
        // success, not merely the first error in the turn.
        val lintFail = tool("1", "bash", """{"command":"make lint"}""", isError = true)
        val testFail = tool("2", "bash", """{"command":"make test"}""", isError = true)
        val testOk = tool("3", "bash", """{"command":"make test"}""")
        assertEquals(setOf("2"), summarizeTurnDigest(listOf(lintFail, testFail, testOk)).fixedErrorIds)
        assertEquals(setOf("1"), summarizeTurnDigest(listOf(failing, sameRetry)).fixedErrorIds)
        assertEquals(0, summarizeTurnDigest(listOf(failing, otherSuccess)).errorsFixed)
        assertEquals(0, summarizeTurnDigest(listOf(tool("1", "bash"))).errorsFixed)
    }

    @Test
    fun digestTodoFailureFixedOnlyBySameTaskSuccess() {
        val failing = tool("1", "todo", """{"op":"start","task":"Fix lint"}""", isError = true)
        val otherTask = tool("2", "todo", """{"op":"start","task":"Fix tests"}""")
        val sameRetry = tool("3", "todo", """{"op":"start","task":"Fix lint"}""")
        assertEquals(0, summarizeTurnDigest(listOf(failing, otherTask)).errorsFixed)
        assertEquals(
            setOf("1"),
            summarizeTurnDigest(listOf(failing, otherTask, sameRetry)).fixedErrorIds,
        )
        val appendFail = tool("4", "todo", """{"op":"append","items":["Ship A"]}""", isError = true)
        val appendOther = tool("5", "todo", """{"op":"append","items":["Ship B"]}""")
        val appendSame = tool("6", "todo", """{"op":"append","items":["Ship A"]}""")
        assertEquals(0, summarizeTurnDigest(listOf(appendFail, appendOther)).errorsFixed)
        assertEquals(1, summarizeTurnDigest(listOf(appendFail, appendOther, appendSame)).errorsFixed)
    }

    @Test
    fun digestBenignSkippedBashCountsNeitherWay() {
        val digest = summarizeTurnDigest(
            listOf(
                tool("1", "bash", """{"command":"sleep 5"}""", isError = true, errorCode = "cancelled"),
                tool("2", "bash", """{"command":"make test"}"""),
            ),
        )
        assertEquals(1, digest.bashSucceeded)
        assertEquals(0, digest.bashFailed)
        assertEquals(0, digest.errorsFixed)
    }

    @Test
    fun digestRunningToolsAndEvalTargetsSkipPresentation() {
        val digest = summarizeTurnDigest(
            listOf(
                // Running tools render no presentation-driven counts and
                // never match failures; the digest builds none for them.
                tool("1", "bash", """{"command":"sleep 5"}""", running = true),
                tool("2", "eval", """{"code":"1/0"}""", isError = true),
                tool("3", "eval", """{"code":"1/0"}"""),
                tool("4", "web_search", """{"query":"kotlin"}""", isError = true),
                tool("5", "web_search", """{"query":"kotlin"}"""),
            ),
        )
        assertTrue(digest.isRunning)
        assertEquals(0, digest.bashSucceeded)
        assertEquals(0, digest.bashFailed)
        // Eval failure matching keys on raw args; other finished tools
        // key on the presentation collapsed input. Both still match.
        assertEquals(setOf("2", "4"), digest.fixedErrorIds)
        assertEquals(2, digest.errorsFixed)
    }

    @Test
    fun digestPresentationsReuseGatedToolsWithCallerLabels() {
        val edit = tool(
            "4", "edit",
            """{"path":"src/Foo.kt","oldText":"a\nb","newText":"c"}""",
        )
        val result = summarizeTurnDigestWithPresentations(
            listOf(
                tool("1", "read", """{"path":"src/A.kt"}""", running = true),
                edit,
                // Running shell: the digest gate builds no presentation.
                tool("2", "bash", """{"command":"sleep 5"}""", running = true),
            ),
        )
        assertEquals(3, result.digest.toolCount)
        assertEquals(setOf("1", "4"), result.presentations.keys)
        // The reused presentation equals what the card would build
        // standalone, so the card never re-parses.
        assertEquals(
            buildToolPresentation(edit),
            result.presentations.getValue("4"),
        )
        assertTrue(result.presentations.getValue("1").header.contains("src/A.kt"))
    }

    // ---- grep grouping + highlight ----

    @Test
    fun grepGroupsOfGroupsByFileAndKeepsTrailer() {
        val parsed = grepGroupsOf(
            "src/A.kt:10: TODO first\nsrc/A.kt:22:TODO second\nsrc/B.kt-5- context\n[3 matches]",
        )
        assertEquals(2, parsed.groups.size)
        assertEquals("src/A.kt", parsed.groups[0].file)
        assertEquals(2, parsed.groups[0].matches.size)
        assertEquals("10", parsed.groups[0].matches[0].lineNo)
        assertEquals("TODO first", parsed.groups[0].matches[0].text)
        assertEquals("src/B.kt", parsed.groups[1].file)
        assertEquals("-", parsed.groups[1].matches[0].marker)
        assertEquals(listOf("[3 matches]"), parsed.trailer)
    }

    @Test
    fun highlightRangesFindsCaseSensitiveOccurrences() {
        // Engine grep is case-sensitive for literal patterns: only the
        // lowercase occurrence highlights.
        val ranges = highlightRanges("TODO: fix the todo", "todo")
        assertEquals(listOf(14..17), ranges)
        assertTrue(highlightRanges("nothing", "todo").isEmpty())
        assertTrue(highlightRanges("todo", null).isEmpty())
        assertTrue(highlightRanges("todo", "").isEmpty())
    }


    // ---- group progress ----
    @Test
    fun groupProgressLabelOnlyWhileRunning() {
        val tools = listOf(tool("1", "read"), tool("2", "read"), tool("3", "read", running = true))
        assertEquals("2/3 done", groupProgressLabel(tools))
        assertNull(groupProgressLabel(tools.map { it.copy(running = false) }))
        assertNull(groupProgressLabel(emptyList()))
    }

    // ---- model display name + thinking label ----

    @Test
    fun modelDisplayNameStripsProviderPrefixAfterFirstSlash() {
        assertEquals("gpt-5", dev.aragent.core.ui.modelDisplayName("openai/gpt-5"))
        assertEquals("b/c", dev.aragent.core.ui.modelDisplayName("a/b/c"))
        assertEquals("gpt-5", dev.aragent.core.ui.modelDisplayName("gpt-5"))
        assertEquals("", dev.aragent.core.ui.modelDisplayName(""))
        assertEquals("gpt-5", dev.aragent.core.ui.modelDisplayName("  openai/gpt-5  "))
    }

    @Test
    fun thinkingDurationLabelFormatsOnlyPositiveDurations() {
        assertEquals("4s", thinkingDurationLabel(4_000L))
        assertEquals("1.5s", thinkingDurationLabel(1_500L))
        assertNull(thinkingDurationLabel(null))
        assertNull(thinkingDurationLabel(0L))
        assertNull(thinkingDurationLabel(-1L))
    }

    @Test
    fun thinkingTopicStripsMarkdownAndCapsLength() {
        assertEquals("Plan the fix", thinkingTopic(listOf("## Plan the fix\nsecond line")))
        assertEquals("Analyze code now", thinkingTopic(listOf("\n  **Analyze** `code`   now  \n")))
        assertEquals("", thinkingTopic(listOf("   ", "\n\n")))
        assertEquals("", thinkingTopic(emptyList()))
        val long = "a".repeat(THINKING_TOPIC_MAX_CHARS + 10)
        assertEquals("a".repeat(THINKING_TOPIC_MAX_CHARS) + "…", thinkingTopic(listOf(long)))
    }
}
