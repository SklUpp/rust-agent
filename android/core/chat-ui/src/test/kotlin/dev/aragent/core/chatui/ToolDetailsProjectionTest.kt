package dev.aragent.core.chatui

import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * Regression coverage for the details projection paths not exercised by
 * ToolPresentationTest/ChatUiMachinesTest: the backend string shape of
 * `details.displayReadTargets`, `mergeFacts` dedupe/timeout supersede,
 * and timeout/alias edges of `detailsFactsOf`.
 */
class ToolDetailsProjectionTest {

    private fun argsOf(raw: String): Map<String, JsonValue>? = parseToolJsonObject(raw)?.entries

    private fun readTool(detailsJson: String) = ToolRun(
        id = "r1",
        name = "read",
        args = """{"path":"src/X.kt"}""",
        running = false,
        detailsJson = detailsJson,
    )

    // ---- readTargetsOf: backend string shape ----
    // crates/aragent-engine/src/tools/read.rs emits displayReadTargets as
    // plain display strings ("path", "path:130-150", "path:10-", "path:-2"),
    // never objects. The Str branch must pass them through verbatim:
    // re-parsing ranges would corrupt open/tail selectors and colon paths.

    @Test
    fun readTargetsBackendStringShapePassesThroughVerbatim() {
        val tool = readTool(
            """{"displayReadTargets":["tmp.txt:130-150","a.txt:10-","b.txt:-2","a:b.txt","a;b.txt"]}""",
        )
        assertEquals(
            listOf("tmp.txt:130-150", "a.txt:10-", "b.txt:-2", "a:b.txt", "a;b.txt"),
            readTargetsOf(tool, argsOf(tool.args), fallbackLine = "src/X.kt"),
        )
    }

    @Test
    fun readTargetsBackendStringShapeDrivesHeaderCountAndExpandedList() {
        // Details contain the resolved multi-target list while args carry
        // only the collapsed source spec: both the expanded list and the
        // header count must use the resolved targets.
        val p = buildToolPresentation(
            ToolRun(
                id = "r2",
                name = "read",
                args = """{"files":["src/*.kt"]}""",
                output = "x",
                running = false,
                detailsJson = """{"displayReadTargets":["tmp.txt:130-150","missing.txt"]}""",
            ),
        )
        assertEquals(listOf("tmp.txt:130-150", "missing.txt"), p.readTargets)
        assertEquals(listOf("tmp.txt:130-150, missing.txt", "2"), p.headerSegments)
        assertEquals(
            listOf(HeaderTokenKind.Value, HeaderTokenKind.Meta),
            p.headerTokens.map { it.kind },
        )
        assertEquals("Read tmp.txt:130-150, missing.txt 2", p.header)
        assertEquals(false, p.header.contains("[doc]"))
    }

    @Test
    fun readTargetsMalformedEntriesDropAndDuplicatesDedupeInOrder() {
        val tool = readTool(
            """{"displayReadTargets":["tmp.txt:130-150"," ","tmp.txt:130-150",7,{"ranges":[[1,2]]},"b.txt"]}""",
        )
        assertEquals(
            listOf("tmp.txt:130-150", "b.txt"),
            readTargetsOf(tool, argsOf(tool.args), fallbackLine = "src/X.kt"),
        )
    }

    @Test
    fun readTargetsEmptyDetailsFallThroughToFilesThenArgsThenFallback() {
        // Empty displayReadTargets must not mask details.files.
        val filesTool = readTool("""{"displayReadTargets":[],"files":["f.txt:1-2"]}""")
        assertEquals(
            listOf("f.txt:1-2"),
            readTargetsOf(filesTool, argsOf(filesTool.args), fallbackLine = "src/X.kt"),
        )
        // Blank-only display targets fall through to args files.
        val argsTool = readTool("""{"displayReadTargets":["  "]}""")
        assertEquals(
            listOf("arg.txt"),
            readTargetsOf(argsTool, argsOf("""{"files":["arg.txt"]}"""), fallbackLine = "src/X.kt"),
        )
        // All-malformed details fall through to the trimmed fallback line.
        val malformedTool = readTool("""{"displayReadTargets":[{"ranges":[[1,2]]}]}""")
        assertEquals(
            listOf("fb.txt:3-4"),
            readTargetsOf(malformedTool, null, fallbackLine = " fb.txt:3-4 "),
        )
        assertEquals(
            emptyList<String>(),
            readTargetsOf(malformedTool, null, fallbackLine = " "),
        )
    }

    // ---- detailsFactsOf: timeout requested/effective edges ----

    @Test
    fun detailsFactsBashTimeoutRequestedOnlyDefaultEffectiveAndEqual() {
        // Requested equal to effective renders no "req" token.
        assertEquals(
            emptyList<String>(),
            detailsFactsOf("bash", """{"timeoutSeconds":3600,"requestedTimeoutSeconds":3600}"""),
        )
        // Requested timeout is never a slot-3 fact.
        assertEquals(
            emptyList<String>(),
            detailsFactsOf("bash", """{"requestedTimeoutSeconds":9999}"""),
        )
        assertEquals(
            emptyList<String>(),
            detailsFactsOf("bash", """{"timeoutSeconds":300,"requestedTimeoutSeconds":9999}"""),
        )
    }

    @Test
    fun detailsFactsBashTimeoutSnakeAliasesAndDisabledSuppression() {
        assertEquals(
            listOf("250ms"),
            detailsFactsOf(
                "bash",
                """{"timeout_seconds":60,"requested_timeout_seconds":120,"wall_time_ms":250}""",
            ),
        )
        // Timeout fields (including disabled) never render as facts.
        assertEquals(
            emptyList<String>(),
            detailsFactsOf(
                "bash",
                """{"timeout_disabled":true,"timeout_seconds":3600,"requested_timeout_seconds":9}""",
            ),
        )
        assertEquals(
            emptyList<String>(),
            detailsFactsOf("bash", """{"timeoutDisabled":false,"timeoutSeconds":60}"""),
        )
    }

    @Test
    fun detailsFactsStringEncodedNumbersAndTruncatedJson() {
        // longFieldOf accepts string-encoded numbers (Str branch).
        assertEquals(
            listOf("exit 3"),
            detailsFactsOf("bash", """{"exitCode":"3","timeoutSeconds":"60"}"""),
        )
        // Truncated details parse to null and project nothing.
        assertEquals(emptyList<String>(), detailsFactsOf("bash", """{"exitCode":3"""))
    }

    @Test
    fun detailsFactsEvalPersistentFalseNotesStringAndCanceledSpelling() {
        // Explicit persistent:false wins over stateless:false.
        assertEquals(
            emptyList<String>(),
            detailsFactsOf("eval", """{"persistent":false,"stateless":false}"""),
        )
        // US-spelling "canceled" is an accepted alias for "cancelled".
        assertEquals(
            listOf("cancelled"),
            detailsFactsOf("bash", """{"canceled":true}"""),
        )
        // Read notes are inline body text, never a counted fact.
        assertEquals(emptyList<String>(), detailsFactsOf("read", """{"notes":"heads up"}"""))
        assertEquals(emptyList<String>(), detailsFactsOf("read", """{"notes":"  "}"""))
    }

    // ---- mergeFacts ----

    @Test
    fun mergeFactsDedupesExactDuplicatesAtDetailsPosition() {
        // Exact duplicates render once, at their detailsFacts position:
        // surviving arg facts keep their order, details facts follow.
        assertEquals(
            listOf("pty", "lim 5", "exit 3", "timed out"),
            mergeFacts(listOf("pty", "exit 3", "lim 5"), listOf("exit 3", "timed out")),
        )
        assertEquals(
            listOf("pty"),
            mergeFacts(listOf("pty"), emptyList()),
        )
    }

    @Test
    fun mergeFactsDetailsTimeoutSupersedesArgsTimeoutToken() {
        // The effective details timeout replaces (not duplicates) the
        // requested args token; the "req" token is not a timeout token.
        assertEquals(
            listOf("pty", "⏱ 3600s", "req 9999s"),
            mergeFacts(listOf("⏱ 9999s", "pty"), listOf("⏱ 3600s", "req 9999s")),
        )
        // "⏱ off" supersedes an args timeout too.
        assertEquals(
            listOf("⏱ off"),
            mergeFacts(listOf("⏱ 30s"), listOf("⏱ off")),
        )
        // Without a details timeout token the args timeout survives.
        assertEquals(
            listOf("⏱ 30s", "pty", "exit 3"),
            mergeFacts(listOf("⏱ 30s", "pty"), listOf("exit 3")),
        )
    }
}
