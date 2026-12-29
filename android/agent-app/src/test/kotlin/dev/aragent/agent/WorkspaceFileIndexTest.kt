package dev.aragent.agent

import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class WorkspaceFileIndexTest {

    @Test
    fun fuzzyScoreSubsequenceRules() {
        assertNotNull(fuzzyScore("src/main/kotlin/App.kt", "app"))
        assertNotNull(fuzzyScore("src/Main.kt", "MAIN"))
        assertNull(fuzzyScore("src/main.kt", "xyz"))
        assertNull(fuzzyScore("ab", "ba"))
        assertEquals(0, fuzzyScore("anything", ""))
        // basename contiguous hits beat scattered deep-path hits
        val base = fuzzyScore("deep/nested/path/file.kt", "file")!!
        val scattered = fuzzyScore("fxxixlxxe.kt", "file")!!
        assertTrue("basename $base > scattered $scattered", base > scattered)
    }

    @Test
    fun suggestionsWalkSkipsHiddenAndCaps() {
        val root = Files.createTempDirectory("ws-index").toFile()
        try {
            File(root, "src").mkdirs()
            File(root, "src/Main.kt").writeText("x")
            File(root, "src/Util.kt").writeText("x")
            File(root, ".git").mkdirs()
            File(root, ".git/config").writeText("x")
            File(root, "README.md").writeText("x")
            val index = WorkspaceFileIndex()
            val all = index.suggestions(root.absolutePath, "")
            assertEquals(listOf("README.md", "src/Main.kt", "src/Util.kt"), all)
            val filtered = index.suggestions(root.absolutePath, "main")
            assertEquals(listOf("src/Main.kt"), filtered)
            // blank root yields nothing; cache keyed by root
            assertEquals(emptyList<String>(), index.suggestions("", "main"))
            assertEquals(filtered, index.suggestions(root.absolutePath, "main"))
        } finally {
            root.deleteRecursively()
        }
    }
}
