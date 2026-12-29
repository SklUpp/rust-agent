package dev.aragent.core.chatui

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Search
import dev.aragent.core.ui.AragentIcons
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ToolRendererRegistryTest {

    private fun presentation(
        name: String,
        args: String,
        output: String = "",
        detailsJson: String = "",
    ): ToolPresentation = buildToolPresentation(
        ToolRun(id = "r1", name = name, args = args, output = output, running = false, detailsJson = detailsJson),
    )

    private fun spec(name: String) = ToolRendererRegistry.specFor(name)

    @Test
    fun specTableMatchesLegacyCardDispatches() {
        val shell = spec("bash")
        assertEquals(shell, spec("shell"))
        assertEquals(ToolIconKind.TerminalPrompt, shell.iconKind)
        assertEquals(ToolCardArchetype.CodeOutput, shell.archetype)
        assertEquals(ToolCommandMode.Shell, shell.commandMode)
        assertEquals(ToolDigestBucket.Shell, shell.digestBucket)
        assertFalse(shell.showExpandedTarget)
        assertTrue(shell.payloadMarkdown)

        val read = spec("read")
        assertEquals(ToolIconKind.FileText, read.iconKind)
        assertEquals(ToolCardArchetype.FilePreview, read.archetype)
        assertEquals(ToolBodyKind.Read, read.bodyKind)
        assertEquals(ToolDigestBucket.Read, read.digestBucket)
        assertFalse(read.showExpandedTarget)

        assertEquals(ToolIconKind.Pencil, spec("edit").iconKind)
        assertEquals(ToolIconKind.DoublePencil, spec("apply_patch").iconKind)
        assertEquals(ToolIconKind.LetterPencil, spec("ast_edit").iconKind)
        assertEquals(ToolCardArchetype.DiffCard, spec("edit").archetype)
        assertEquals(ToolCardArchetype.DiffCard, spec("apply_patch").archetype)
        assertEquals(ToolCardArchetype.DiffCard, spec("write").archetype)
        assertEquals(ToolCardArchetype.DiffCard, spec("ast_edit").archetype)
        assertEquals(ToolBodyKind.DiffEdit, spec("edit").bodyKind)
        assertEquals(ToolBodyKind.DiffEdit, spec("apply_patch").bodyKind)
        assertEquals(ToolDigestBucket.Changed, spec("edit").digestBucket)
        assertEquals(ToolBodyKind.AstEdit, spec("ast_edit").bodyKind)
        assertEquals(ToolIconKind.Edit, spec("write").iconKind)
        assertEquals(ToolBodyKind.Standard, spec("write").bodyKind)
        assertEquals(ToolDigestBucket.Changed, spec("write").digestBucket)
        assertTrue(spec("write").payloadWrap)
        assertFalse(spec("edit").payloadWrap)

        for (name in listOf("ast_grep")) {
            assertEquals(ToolIconKind.Search, spec(name).iconKind)
            assertEquals(ToolCardArchetype.FilePreview, spec(name).archetype)
            assertEquals(ToolDigestBucket.SearchContext, spec(name).digestBucket)
            assertTrue(spec(name).splitInJoiner)
            assertTrue(spec(name).isListBody)
            assertTrue(spec(name).showHeaderValueTokens)
        }
        assertEquals(ToolIconKind.FolderStroke, spec("glob").iconKind)
        assertEquals(ToolCardArchetype.FilePreview, spec("glob").archetype)
        assertEquals(ToolDigestBucket.SearchContext, spec("glob").digestBucket)
        assertTrue(spec("glob").splitInJoiner)
        assertTrue(spec("glob").isListBody)
        assertTrue(spec("glob").showHeaderValueTokens)
        assertEquals(ToolDigestBucket.Grep, spec("grep").digestBucket)
        assertEquals(ToolIconKind.Search, spec("grep").iconKind)
        assertTrue(spec("grep").splitInJoiner)
        assertFalse(spec("grep").isListBody)
        assertTrue(spec("grep").showHeaderValueTokens)

        val eval = spec("eval")
        assertEquals(ToolIconKind.CodeBrackets, eval.iconKind)
        assertEquals(ToolCardArchetype.CodeOutput, eval.archetype)
        assertEquals(ToolCommandMode.Eval, eval.commandMode)
        assertEquals(ToolDigestBucket.Eval, eval.digestBucket)
        assertEquals(ToolFailureTarget.RawArgs, eval.failureTarget)

        val todo = spec("todo")
        assertEquals(ToolIconKind.Todo, todo.iconKind)
        assertEquals(ToolCardArchetype.StructuredCard, todo.archetype)
        assertEquals(ToolBodyKind.Todo, todo.bodyKind)
        assertEquals(ToolFailureTarget.Todo, todo.failureTarget)
        assertFalse(todo.showExpandedTarget)

        val ask = spec("ask")
        assertEquals(ToolIconKind.Help, ask.iconKind)
        assertEquals(ToolCardArchetype.StructuredCard, ask.archetype)
        assertTrue(ask.blankHeader)
        assertFalse(ask.payloadMarkdown)
        assertTrue(ask.uncappedBody)
        assertFalse(ask.showExpandedTarget)
        assertEquals(ToolBodyKind.Ask, ask.bodyKind)
        assertFalse(ask.showHeaderValueTokens)

        assertEquals(ToolIconKind.Globe, spec("web_search").iconKind)
        assertEquals(ToolCardArchetype.FilePreview, spec("web_search").archetype)
        assertFalse(spec("web_search").showHeaderValueTokens)
        assertEquals(ToolDigestBucket.None, spec("web_search").digestBucket)
        assertTrue(spec("think").titleItalic)
        assertEquals(ToolIconKind.Psychology, spec("think").iconKind)
        assertEquals(ToolCardArchetype.StructuredCard, spec("think").archetype)
        assertEquals(ToolIconKind.FindLetter, spec("find").iconKind)
        assertEquals(ToolCardArchetype.MatchList, spec("find").archetype)
        assertTrue(spec("find").isListBody)
        assertEquals(ToolDigestBucket.None, spec("find").digestBucket)
    }

    @Test
    fun toolIconForMapsEveryIconKind() {
        assertEquals(AragentIcons.Outlined.TerminalPrompt, toolIconFor("shell"))
        assertEquals(AragentIcons.Outlined.FileText, toolIconFor("read"))
        assertEquals(AragentIcons.Outlined.EditNote, toolIconFor("write"))
        assertEquals(AragentIcons.Outlined.TodoChecklist, toolIconFor("todo"))
        assertEquals(Icons.Outlined.Search, toolIconFor("grep"))
        assertEquals(AragentIcons.Outlined.FolderStroke, toolIconFor("glob"))
        assertEquals(AragentIcons.Outlined.GitBranch, toolIconFor("git"))
        assertEquals(AragentIcons.Outlined.CodeBrackets, toolIconFor("eval"))
        assertEquals(AragentIcons.Outlined.HelpOutline, toolIconFor("ask"))
        assertEquals(AragentIcons.Outlined.Language, toolIconFor("web_search"))
        assertEquals(AragentIcons.Outlined.Psychology, toolIconFor("think"))
        assertEquals(AragentIcons.Outlined.FindLetter, toolIconFor("find"))
        assertEquals(AragentIcons.Outlined.Pencil, toolIconFor("edit"))
        assertEquals(AragentIcons.Outlined.DoublePencil, toolIconFor("apply_patch"))
        assertEquals(AragentIcons.Outlined.LetterPencil, toolIconFor("ast_edit"))
        assertEquals(AragentIcons.Outlined.GlobeDownload, toolIconFor("web_fetch"))
        assertEquals(AragentIcons.Outlined.WrenchQuestion, toolIconFor("custom_tool"))
    }

    @Test
    fun specLookupIsExactLowercaseFullNameWithGenericFallback() {
        val fallback = ToolRendererRegistry.fallback
        assertEquals(ToolIconKind.WrenchQuestion, fallback.iconKind)
        assertEquals(ToolBodyKind.Standard, fallback.bodyKind)
        assertEquals(ToolCommandMode.None, fallback.commandMode)
        assertEquals(ToolDigestBucket.None, fallback.digestBucket)
        assertEquals(ToolFailureTarget.Collapsed, fallback.failureTarget)
        assertTrue(fallback.payloadMarkdown)
        assertTrue(fallback.showExpandedTarget)
        assertFalse(fallback.titleItalic)
        assertFalse(fallback.blankHeader)
        assertFalse(fallback.payloadWrap)
        assertFalse(fallback.splitInJoiner)
        assertFalse(fallback.isListBody)
        assertFalse(fallback.uncappedBody)
        assertFalse(fallback.showHeaderValueTokens)

        // Uppercase resolves through lowercasing, like every legacy site.
        assertEquals(spec("bash"), spec("BASH"))
        assertEquals(spec("read"), spec("READ"))
        assertEquals(toolIconFor("bash"), toolIconFor("BASH"))
        assertEquals(toolIconFor("bash"), toolIconFor("shell"))
        assertNotEquals(toolIconFor("bash"), toolIconFor("read"))

        // No scheme stripping in the registry: xd:// names never match
        // a plain row, while display naming stays humanized-local.
        assertEquals(fallback, spec("xd://x/ast_edit"))
        assertEquals(fallback, spec("XD://X/AST_EDIT"))
        // web_fetch is an explicit row equal to the fallback except
        // showHeaderValueTokens (legacy header-value display).
        val webFetch = spec("web_fetch")
        assertNotEquals(fallback, webFetch)
        assertEquals(
            fallback.copy(
                iconKind = ToolIconKind.GlobeDownload,
                showHeaderValueTokens = true,
                archetype = ToolCardArchetype.FilePreview,
            ),
            webFetch,
        )
        assertEquals(ToolCardArchetype.FilePreview, webFetch.archetype)
        assertEquals(ToolIconKind.GlobeDownload, webFetch.iconKind)
        assertEquals(ToolBodyKind.Standard, webFetch.bodyKind)
        assertEquals(ToolCommandMode.None, webFetch.commandMode)
        assertEquals(ToolDigestBucket.None, webFetch.digestBucket)
        assertEquals(ToolFailureTarget.Collapsed, webFetch.failureTarget)
        assertTrue(webFetch.payloadMarkdown)
        assertTrue(webFetch.showExpandedTarget)
        assertTrue(webFetch.showHeaderValueTokens)
        assertEquals(webFetch, spec("WEB_FETCH"))
        assertEquals(fallback, spec("custom_tool"))
        assertEquals(fallback, spec(""))
        assertEquals("Ast edit", toolDisplayName("xd://x/ast_edit"))
        assertEquals("AST edit", toolDisplayName("ast_edit"))
        assertEquals("Web search", toolDisplayName("web_search"))
        assertEquals("Web fetch", toolDisplayName("web_fetch"))
    }

    @Test
    fun xdAstEditPresentationStaysGenericWithDetailsDiff() {
        val plain = presentation("xd://x/ast_edit", """{"path":"src/Foo.kt"}""")
        assertEquals("Ast edit src/Foo.kt", plain.header)
        assertNull(plain.diffLines)

        // details.diff is not name-gated, so a generic diff still lands.
        val withDiff = presentation(
            "xd://x/ast_edit", """{"path":"src/Foo.kt"}""",
            detailsJson = """{"diff":"-1|old\n+1|new"}""",
        )
        assertNotNull(withDiff.diffLines)
        assertEquals(2, withDiff.diffLines?.size)
    }

    @Test
    fun xdResolutionDevicesResolveToWriteOrApplyPatchSpecs() {
        // Name-form devices: resolve/reject dispatch as write.
        assertEquals(spec("write"), spec("xd://resolve"))
        assertEquals(spec("write"), spec("xd://reject"))
        assertEquals(AragentIcons.Outlined.EditNote, toolIconFor("xd://resolve"))
        // Write-path form (the real Rust shape): path arg targets
        // the device, content is only the reason sentence.
        val writeResolve = parseToolArgs("""{"path":"xd://resolve","content":"go"}""")
        assertEquals(spec("write"), ToolRendererRegistry.specFor("write", writeResolve))
        val writeReject = parseToolArgs("""{"path":"xd://reject","content":"no"}""")
        assertEquals(spec("write"), ToolRendererRegistry.specFor("write", writeReject))
        // Resolve carrying patch/input args gets apply_patch specs.
        val patchArgs = parseToolArgs("""{"path":"xd://resolve","patch":"*** Update File: a.kt"}""")
        assertEquals(spec("apply_patch"), ToolRendererRegistry.specFor("write", patchArgs))
        assertEquals(spec("apply_patch"), ToolRendererRegistry.specFor("xd://resolve", patchArgs))
        val inputArgs = parseToolArgs("""{"input":"*** Update File: a.kt"}""")
        assertEquals(spec("apply_patch"), ToolRendererRegistry.specFor("xd://resolve", inputArgs))
        // Non-device xd names stay generic (existing behavior).
        assertEquals(ToolRendererRegistry.fallback, spec("xd://x/ast_edit"))
        assertEquals(ToolRendererRegistry.fallback, spec("xd://propose"))
    }

    @Test
    fun digestGateMatchesLegacyPresentationBuildRule() {
        for (name in listOf("edit", "write", "apply_patch", "ast_edit", "read", "grep")) {
            assertTrue("$name running", spec(name).needsPresentationForDigest(running = true))
        }
        for (name in listOf("bash", "shell", "eval", "todo", "ask", "glob", "ast_grep", "think", "web_search", "web_fetch", "find", "custom")) {
            assertFalse("$name running", spec(name).needsPresentationForDigest(running = true))
            assertEquals(
                "$name finished builds unless eval/todo",
                name != "eval" && name != "todo",
                spec(name).needsPresentationForDigest(running = false),
            )
        }
    }

    @Test
    fun digestBucketsShellEvalAndContextNames() {
        fun tool(id: String, name: String, isError: Boolean = false) = ToolRun(
            id = id, name = name, args = "{}", running = false, isError = isError,
        )
        val digest = summarizeTurnDigest(
            listOf(
                tool("1", "shell"),
                tool("2", "BASH", isError = true),
                tool("3", "eval"),
                tool("4", "eval", isError = true),
                tool("5", "find"),
            ),
        )
        assertEquals(1, digest.bashSucceeded)
        assertEquals(1, digest.bashFailed)
        assertEquals(1, digest.codeSucceeded)
        assertEquals(1, digest.codeFailed)
        assertEquals(0, digest.readCount)
        assertEquals(0, digest.searchCount)

        assertEquals(setOf("read", "glob", "grep", "ast_grep"), CONTEXT_TOOL_NAMES)
        assertEquals(CONTEXT_TOOL_NAMES, ToolRendererRegistry.contextToolNames)
        assertTrue(isContextToolName("READ"))
        assertTrue(isContextToolName("ast_grep"))
        assertFalse(isContextToolName("find"))
        assertFalse(isContextToolName("xd://x/read"))

        val liveXd = summarizeTurnDigest(
            listOf(ToolRun(id = "1", name = "xd://x/ast_edit", args = "{}", running = true)),
        )
        assertEquals("Ast edit", liveXd.currentToolName)
    }

    @Test
    fun characterizationHeadersForShellFindWebFetchAndUppercase() {
        val shell = presentation("shell", """{"command":"ls -la"}""", output = "x")
        assertEquals("Shell", shell.headerName)
        assertEquals(listOf("ls -la"), shell.headerSegments)
        assertEquals("Shell ls -la", shell.header)
        assertEquals("ls -la", shell.targetLine)
        assertEquals("ls -la", shell.fullCommand)

        // Presentation lowercases the name before synthesis, as before.
        assertEquals("Bash ls -la", presentation("BASH", """{"command":"ls -la"}""").header)

        val find = presentation("find", """{"pattern":"*.kt"}""")
        assertEquals("Find", find.headerName)
        assertEquals(listOf("*.kt"), find.headerSegments)
        assertEquals("Find *.kt", find.header)

        val webFetch = presentation("web_fetch", """{"url":"https://example.com/a"}""")
        assertEquals("Web fetch", webFetch.headerName)
        assertEquals(listOf("https://example.com/a"), webFetch.headerSegments)

        val write = presentation("write", """{"path":"src/Foo.kt","content":"hi"}""")
        assertEquals("Write", write.headerName)
        assertEquals(listOf("src/Foo.kt"), write.headerSegments)
        assertEquals("hi", write.argsText)
    }

}
