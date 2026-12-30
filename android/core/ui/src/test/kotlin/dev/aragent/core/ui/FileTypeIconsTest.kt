package dev.aragent.core.ui

import org.junit.Assert.assertEquals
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
}
