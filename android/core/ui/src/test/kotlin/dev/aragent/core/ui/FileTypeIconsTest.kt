package dev.aragent.core.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class FileTypeIconsTest {

    @Test
    fun resolvesKnownExtensionCaseInsensitively() {
        assertEquals(FileTypeIcons.Kotlin, fileTypeIcon("Main.kt"))
        assertEquals(FileTypeIcons.Kotlin, fileTypeIcon("Main.KTS"))
        assertEquals(FileTypeIcons.Python, fileTypeIcon("tool.PY"))
        assertEquals(FileTypeIcons.Yaml, fileTypeIcon("config.yml"))
        assertEquals(FileTypeIcons.GoMod, fileTypeIcon("module/go.mod"))
    }

    @Test
    fun stripsDirectoriesAndToolRangeSuffixes() {
        assertEquals(FileTypeIcons.Kotlin, fileTypeIcon("/src/Main.kt"))
        assertEquals(FileTypeIcons.Xml, fileTypeIcon("res/layout/main.xml:10"))
        assertEquals(FileTypeIcons.TypeScript, fileTypeIcon("src/app.ts:12-20"))
        assertEquals(FileTypeIcons.TypeScript, fileTypeIcon("src/app.ts:12-20,30-40"))
        assertEquals(FileTypeIcons.Python, fileTypeIcon("C:\\work\\tool.py:-5"))
        assertEquals(FileTypeIcons.Rust, fileTypeIcon("crates/lib.rs:3-"))
    }

    @Test
    fun resolvesSpecialFilenamesBeforeExtensions() {
        assertEquals(FileTypeIcons.Docker, fileTypeIcon("deploy/Dockerfile"))
        assertEquals(FileTypeIcons.Git, fileTypeIcon(".gitignore"))
        assertEquals(FileTypeIcons.Makefile, fileTypeIcon("Makefile"))
        assertEquals(FileTypeIcons.License, fileTypeIcon("LICENSE.md"))
    }

    @Test
    fun fallsBackForUnknownOrMissingExtension() {
        assertEquals(FileTypeIcons.Txt, fileTypeIcon("notes.xyz"))
        assertEquals(FileTypeIcons.Txt, fileTypeIcon("plainnotes"))
        assertEquals(FileTypeIcons.Txt, fileTypeIcon(""))
    }

    @Test
    fun monogramIconsCarryFilledGlyphPaths() {
        // ATT-33 P0: PIXEL_FONT glyphs use '1' cells; the pattern
        // drawer must fill them (it once only drew '#', leaving every
        // monogram blank). A two-letter monogram adds dozens of
        // segments over the sheet outline alone.
        fun groupChildren(
            group: androidx.compose.ui.graphics.vector.VectorGroup,
        ): List<androidx.compose.ui.graphics.vector.VectorNode> {
            val field = group.javaClass.getDeclaredField("children")
            field.isAccessible = true
            @Suppress("UNCHECKED_CAST")
            return field.get(group) as List<androidx.compose.ui.graphics.vector.VectorNode>
        }

        fun segmentCount(node: androidx.compose.ui.graphics.vector.VectorNode): Int =
            when (node) {
                is androidx.compose.ui.graphics.vector.VectorPath -> node.pathData.size
                is androidx.compose.ui.graphics.vector.VectorGroup ->
                    groupChildren(node).sumOf { segmentCount(it) }
                else -> 0
            }
        val segments = segmentCount(FileTypeIcons.Kotlin.root)
        assertTrue("monogram segments: $segments", segments > 50)
    }
}
