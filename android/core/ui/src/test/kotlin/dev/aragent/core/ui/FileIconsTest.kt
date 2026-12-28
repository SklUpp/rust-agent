package dev.aragent.core.ui

import org.junit.Assert.assertEquals
import org.junit.Test

class FileIconsTest {

    @Test
    fun resolvesKnownExtensionCaseInsensitively() {
        assertEquals(R.drawable.fileicon_kotlin, FileIcons.drawableForExtension("kt"))
        assertEquals(R.drawable.fileicon_kotlin, FileIcons.drawableForExtension(".KTS"))
        assertEquals(R.drawable.fileicon_python, FileIcons.drawableForExtension("PY"))
        assertEquals(R.drawable.fileicon_yaml, FileIcons.drawableForExtension("yml"))
        assertEquals(R.drawable.fileicon_go_mod, FileIcons.drawableForPath("module/go.mod"))
    }

    @Test
    fun stripsDirectoriesAndToolRangeSuffixes() {
        assertEquals(R.drawable.fileicon_kotlin, FileIcons.drawableForPath("/src/Main.kt"))
        assertEquals(R.drawable.fileicon_xml, FileIcons.drawableForPath("res/layout/main.xml:10"))
        assertEquals(R.drawable.fileicon_typescript, FileIcons.drawableForPath("src/app.ts:12-20"))
        assertEquals(R.drawable.fileicon_typescript, FileIcons.drawableForPath("src/app.ts:12-20,30-40"))
        assertEquals(R.drawable.fileicon_python, FileIcons.drawableForPath("C:\\work\\tool.py:-5"))
        assertEquals(R.drawable.fileicon_rust, FileIcons.drawableForPath("crates/lib.rs:3-"))
    }

    @Test
    fun resolvesSpecialFileNamesBeforeExtension() {
        assertEquals(R.drawable.fileicon_docker, FileIcons.drawableForPath("docker/Dockerfile"))
        assertEquals(R.drawable.fileicon_makefile, FileIcons.drawableForPath("Makefile"))
        assertEquals(R.drawable.fileicon_cmake, FileIcons.drawableForPath("CMakeLists.txt"))
        assertEquals(R.drawable.fileicon_git, FileIcons.drawableForPath("repo/.gitignore"))
        assertEquals(R.drawable.fileicon_settings, FileIcons.drawableForPath(".env"))
        assertEquals(R.drawable.fileicon_license, FileIcons.drawableForPath("LICENSE"))
    }

    @Test
    fun fallsBackToDocumentForUnknownOrMissingExtension() {
        assertEquals(R.drawable.fileicon_document, FileIcons.drawableForExtension(""))
        assertEquals(R.drawable.fileicon_document, FileIcons.drawableForExtension("unknown"))
        assertEquals(R.drawable.fileicon_document, FileIcons.drawableForPath("src/Makefile.unknown"))
        assertEquals(R.drawable.fileicon_document, FileIcons.drawableForPath("src/noextension"))
        assertEquals(R.drawable.fileicon_document, FileIcons.drawableForPath(""))
        assertEquals(R.drawable.fileicon_document, FileIcons.drawableForPath("src/trailing."))
    }

    @Test
    fun mapsMediaAndArchiveExtensions() {
        assertEquals(R.drawable.fileicon_image, FileIcons.drawableForExtension("jpg"))
        assertEquals(R.drawable.fileicon_pdf, FileIcons.drawableForExtension("pdf"))
        assertEquals(R.drawable.fileicon_audio, FileIcons.drawableForExtension("mp3"))
        assertEquals(R.drawable.fileicon_video, FileIcons.drawableForExtension("mp4"))
        assertEquals(R.drawable.fileicon_table, FileIcons.drawableForExtension("csv"))
        assertEquals(R.drawable.fileicon_zip, FileIcons.drawableForExtension("gz"))
        assertEquals(R.drawable.fileicon_lock, FileIcons.drawableForExtension("lock"))
    }
}
