package dev.aragent.feature.sessions

import org.junit.Assert.assertEquals
import org.junit.Test

class SessionFilterTest {

    private fun entry(
        name: String,
        path: String,
        modified: Long,
        cwd: String? = null,
        sessionName: String? = null,
    ) = SessionEntry(
        name = name,
        path = path,
        modified = modified,
        sessionName = sessionName,
        cwd = cwd,
        canonicalCwd = cwd,
    )

    @Test
    fun workspaceFilterKeepsOnlyMatchingCanonicalCwd() {
        val sessions = listOf(
            entry("A", "/s/a.jsonl", 2_000L, cwd = "/project-a"),
            entry("B", "/s/b.jsonl", 1_000L, cwd = "/project-b"),
            entry("C", "/s/c.jsonl", 3_000L),
        )

        assertEquals(
            listOf("A"),
            filterVisibleSessions(
                sessions = sessions,
                filterByWorkspace = true,
                activeWorkspaceCanonicalPath = "/project-a",
                searchQuery = "",
                pinnedPaths = emptySet(),
            ).map { it.name },
        )
    }

    @Test
    fun searchMatchesNameTitleCwdAndPath() {
        val sessions = listOf(
            entry("alpha", "/s/alpha.jsonl", 1_000L, cwd = "/work/one", sessionName = "Alpha"),
            entry("beta", "/s/beta.jsonl", 2_000L, cwd = "/work/two", sessionName = "Beta"),
        )
        fun search(needle: String) = filterVisibleSessions(
            sessions = sessions,
            filterByWorkspace = false,
            activeWorkspaceCanonicalPath = "/work/one",
            searchQuery = needle,
            pinnedPaths = emptySet(),
        ).map { it.name }

        assertEquals(listOf("alpha"), search("ALP"))
        assertEquals(listOf("beta"), search("two"))
        assertEquals(listOf("beta", "alpha"), search("  "))
    }

    @Test
    fun pinnedEntriesSortBeforeUnpinnedAndThenByModified() {
        val sessions = listOf(
            entry("old", "/s/old.jsonl", 1_000L),
            entry("new", "/s/new.jsonl", 9_000L),
            entry("pinned-old", "/s/pinned.jsonl", 500L),
        )

        assertEquals(
            listOf("pinned-old", "new", "old"),
            filterVisibleSessions(
                sessions = sessions,
                filterByWorkspace = false,
                activeWorkspaceCanonicalPath = null,
                searchQuery = "",
                pinnedPaths = setOf("/s/pinned.jsonl"),
            ).map { it.name },
        )
    }
}
