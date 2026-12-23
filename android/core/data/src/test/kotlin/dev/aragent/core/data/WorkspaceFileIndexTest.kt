package dev.aragent.core.data

import dev.aragent.core.data.workspace.WorkspaceFileIndex
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files

class WorkspaceFileIndexTest {

    @Test
    fun extractAtTokenAcceptsStartAndWhitespacePrefixes() {
        assertEquals("src/Main.kt", WorkspaceFileIndex.extractAtToken("@src/Main.kt")?.query)
        assertEquals("src/Ma", WorkspaceFileIndex.extractAtToken("open @src/Ma")?.query)
        assertEquals("", WorkspaceFileIndex.extractAtToken("open @")?.query)
        assertEquals("a", WorkspaceFileIndex.extractAtToken("(@a")?.query)
    }

    @Test
    fun extractAtTokenRejectsEmailsAndFinishedTokens() {
        assertNull(WorkspaceFileIndex.extractAtToken("user@example.com"))
        assertNull(WorkspaceFileIndex.extractAtToken("@src/Main.kt trailing"))
        assertNull(WorkspaceFileIndex.extractAtToken("no token here"))
        assertNull(WorkspaceFileIndex.extractAtToken(""))
    }

    @Test
    fun filterMatchesRanksPathPrefixAboveNameMatches() {
        val files = listOf(
            "Main.kt",
            "docs/main.md",
            "src/main/kotlin/Main.kt",
            "app/src/MainActivity.kt",
        )

        assertEquals(
            listOf("src/main/kotlin/Main.kt", "app/src/MainActivity.kt"),
            WorkspaceFileIndex.filterMatches(files, "src/main"),
        )
        assertEquals(
            listOf("docs/main.md"),
            WorkspaceFileIndex.filterMatches(files, "docs/main"),
        )
        assertEquals(
            listOf(
                "Main.kt",
                "docs/main.md",
                "app/src/MainActivity.kt",
                "src/main/kotlin/Main.kt",
            ),
            WorkspaceFileIndex.filterMatches(files, "MAIN"),
        )
    }

    @Test
    fun filterMatchesNormalizesQueryAndHonorsLimit() {
        val files = listOf(
            "Main.kt",
            "docs/main.md",
            "src/main/kotlin/Main.kt",
            "app/src/MainActivity.kt",
        )

        assertEquals(
            listOf("Main.kt", "docs/main.md"),
            WorkspaceFileIndex.filterMatches(files, "@./main", limit = 2),
        )
        assertEquals(
            listOf("Main.kt", "app/src/MainActivity.kt"),
            WorkspaceFileIndex.filterMatches(files, "", limit = 2),
        )
        assertTrue(WorkspaceFileIndex.filterMatches(files, "zzz").isEmpty())
        assertTrue(WorkspaceFileIndex.filterMatches(files, "Main", limit = 0).isEmpty())
    }

    @Test
    fun applyAtCompletionReplacesTokenOrAppendsPath() {
        assertEquals(
            "see @src/Main.kt ",
            WorkspaceFileIndex.applyAtCompletion("see @sr", "src/Main.kt"),
        )
        assertEquals(
            "look @a/b.kt ",
            WorkspaceFileIndex.applyAtCompletion("look", "a/b.kt"),
        )
        assertEquals(
            "look @a/b.kt ",
            WorkspaceFileIndex.applyAtCompletion("look ", "a/b.kt"),
        )
        assertEquals(
            "see @src/Main.kt ",
            WorkspaceFileIndex.applyAtCompletion("see @sr", "./src\\Main.kt"),
        )
        assertEquals("@a.kt ", WorkspaceFileIndex.applyAtCompletion("", "a.kt"))
    }

    @Test
    fun scanSkipsHeavyDirectoriesAndSymlinks() = runTest {
        val root = Files.createTempDirectory("workspace-index").toFile()
        try {
            File(root, "src").mkdirs()
            File(root, "src/App.kt").writeText("")
            File(root, "README.md").writeText("")
            for (skipped in listOf(".git", "target", "build", ".gradle", "node_modules", ".idea")) {
                File(root, skipped).mkdirs()
                File(root, "$skipped/ignored.txt").writeText("")
            }

            val files = WorkspaceFileIndex.scan(root)

            assertEquals(listOf("README.md", "src/App.kt"), files)
        } finally {
            root.deleteRecursively()
        }
    }

    @Test
    fun scanHonorsMaxDepthAndMaxFiles() = runTest {
        val root = Files.createTempDirectory("workspace-depth").toFile()
        try {
            File(root, "d1/d2/shallow.txt").apply {
                parentFile?.mkdirs()
                writeText("")
            }
            File(root, "d1/d2/d3/d4/deep.txt").apply {
                parentFile?.mkdirs()
                writeText("")
            }

            val shallow = WorkspaceFileIndex.scan(root, maxFiles = 100, maxDepth = 2)
            assertEquals(listOf("d1/d2/shallow.txt"), shallow)

            File(root, "a.kt").writeText("")
            File(root, "b.kt").writeText("")
            File(root, "c.kt").writeText("")
            val limited = WorkspaceFileIndex.scan(root, maxFiles = 3, maxDepth = 2)
            assertEquals(3, limited.size)
        } finally {
            root.deleteRecursively()
        }
    }
}
