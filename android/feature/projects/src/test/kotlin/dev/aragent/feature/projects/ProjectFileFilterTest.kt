package dev.aragent.feature.projects

import org.junit.Assert.assertEquals
import org.junit.Test

class ProjectFileFilterTest {

    @Test
    fun blankQueryKeepsAllFiles() {
        val files = listOf("app/src/Main.kt", "README.md")
        assertEquals(files, filterFilePaths(files, ""))
        assertEquals(files, filterFilePaths(files, "   "))
    }

    @Test
    fun matchIsCaseInsensitiveAndTrimsQuery() {
        val files = listOf("MainActivity.kt", "README.md", "main.rs")
        assertEquals(
            listOf("MainActivity.kt", "main.rs"),
            filterFilePaths(files, " MAIN "),
        )
    }

    @Test
    fun noMatchYieldsEmptyList() {
        assertEquals(
            emptyList<String>(),
            filterFilePaths(listOf("app/src/Main.kt"), "zzz"),
        )
    }
}
