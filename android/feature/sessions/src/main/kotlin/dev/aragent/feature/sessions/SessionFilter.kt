package dev.aragent.feature.sessions

/**
 * Filters and orders sessions for display. Pure so callers can memoise the result
 * once per input change instead of filtering during recomposition.
 */
internal fun filterVisibleSessions(
    sessions: List<SessionEntry>,
    filterByWorkspace: Boolean,
    activeWorkspaceCanonicalPath: String?,
    searchQuery: String,
    pinnedPaths: Set<String>,
): List<SessionEntry> {
    val target = activeWorkspaceCanonicalPath
    val scoped = if (!filterByWorkspace || target == null) {
        sessions
    } else {
        sessions.filter { it.canonicalCwd == target }
    }
    val needle = searchQuery.trim()
    val searched = if (needle.isEmpty()) {
        scoped
    } else {
        scoped.filter { entry ->
            entry.name.contains(needle, ignoreCase = true) ||
                entry.sessionName.orEmpty().contains(needle, ignoreCase = true) ||
                entry.cwd.orEmpty().contains(needle, ignoreCase = true) ||
                entry.path.contains(needle, ignoreCase = true)
        }
    }
    return searched.sortedWith(
        compareByDescending<SessionEntry> { it.path in pinnedPaths }
            .thenByDescending { it.modified },
    )
}
