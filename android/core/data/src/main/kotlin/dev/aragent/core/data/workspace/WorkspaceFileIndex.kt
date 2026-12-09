package dev.aragent.core.data.workspace

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import java.io.File
import java.nio.file.Files

/**
 * Bounded, asynchronous index of workspace files for `@file` autocomplete in
 * the composer. The walk skips heavy/irrelevant directories and stops at
 * [MAX_FILES]/[MAX_DEPTH], so it stays cheap even for large projects.
 *
 * The matching/completion helpers are pure functions and safe to call from the
 * UI thread.
 */
object WorkspaceFileIndex {
    /** Directory names never descended into. */
    val SKIPPED_DIRECTORIES: Set<String> = setOf(
        ".git",
        "target",
        "build",
        ".gradle",
        "node_modules",
        ".idea",
    )

    const val MAX_FILES = 600
    const val MAX_DEPTH = 6
    const val DEFAULT_MATCH_LIMIT = 15

    /** The `@query` currently being typed at the end of the composer text. */
    data class AtToken(
        val start: Int,
        val end: Int,
        val query: String,
    )

    /**
     * Walks [root] on [Dispatchers.IO] and returns up to [maxFiles] relative
     * paths (forward slashes, sorted). Symlinks and [SKIPPED_DIRECTORIES] are
     * ignored; directories deeper than [maxDepth] are not descended into.
     */
    suspend fun scan(
        root: File,
        maxFiles: Int = MAX_FILES,
        maxDepth: Int = MAX_DEPTH,
    ): List<String> = withContext(Dispatchers.IO) {
        if (maxFiles <= 0 || maxDepth < 0 || !root.isDirectory) return@withContext emptyList()
        val files = ArrayList<String>(minOf(maxFiles, 128))
        val stack = ArrayDeque<Triple<File, String, Int>>()
        stack.addLast(Triple(root, "", 0))
        while (stack.isNotEmpty() && files.size < maxFiles) {
            currentCoroutineContext().ensureActive()
            val (directory, prefix, depth) = stack.removeLast()
            val children = directory.listFiles() ?: continue
            children.sortBy { it.name }
            for (child in children) {
                if (files.size >= maxFiles) break
                val name = child.name
                if (child.isDirectory) {
                    if (name in SKIPPED_DIRECTORIES || isSymbolicLink(child)) continue
                    if (depth < maxDepth) {
                        val childPrefix = if (prefix.isEmpty()) name else "$prefix/$name"
                        stack.addLast(Triple(child, childPrefix, depth + 1))
                    }
                } else if (child.isFile && !isSymbolicLink(child)) {
                    files.add(if (prefix.isEmpty()) name else "$prefix/$name")
                }
            }
        }
        files.sort()
        files
    }

    /**
     * Returns the `@file` token being typed at the end of [draft], or null when
     * the caret is not inside one. `user@host` is not treated as a token.
     */
    fun extractAtToken(draft: String): AtToken? {
        if (draft.isEmpty()) return null
        val at = draft.lastIndexOf('@')
        if (at < 0) return null
        if (at > 0) {
            val previous = draft[at - 1]
            val opensToken = previous.isWhitespace() || previous in "([{\"'"
            if (!opensToken) return null
        }
        for (index in at + 1 until draft.length) {
            if (draft[index].isWhitespace()) return null
        }
        return AtToken(start = at, end = draft.length, query = draft.substring(at + 1))
    }

    /**
     * Ranks [files] against [query] (the text after `@`). Prefix matches on the
     * whole path or a path segment win over fuzzy name matches; ties break on
     * shorter then lexicographically smaller paths.
     */
    fun filterMatches(
        files: List<String>,
        query: String,
        limit: Int = DEFAULT_MATCH_LIMIT,
    ): List<String> {
        if (limit <= 0) return emptyList()
        val normalized = query.trim()
            .trimStart('@')
            .replace('\\', '/')
            .removePrefix("./")
            .lowercase()
        if (normalized.isEmpty()) return files.sorted().take(limit)
        return files.asSequence()
            .mapNotNull { path -> score(path, normalized)?.let { score -> score to path } }
            .sortedWith(compareBy({ it.first }, { it.second.length }, { it.second }))
            .map { it.second }
            .take(limit)
            .toList()
    }

    /**
     * Replaces the active `@query` with `@path ` (or appends it when no token is
     * being typed), keeping the rest of the draft intact.
     */
    fun applyAtCompletion(draft: String, path: String): String {
        val cleaned = path.trim().replace('\\', '/').removePrefix("./")
        if (cleaned.isEmpty()) return draft
        val token = extractAtToken(draft)
        if (token != null) {
            return draft.substring(0, token.start) + "@" + cleaned + " "
        }
        val builder = StringBuilder(draft.length + cleaned.length + 3)
        builder.append(draft)
        val needsSpace = draft.isNotEmpty() && !draft.last().isWhitespace()
        if (needsSpace) builder.append(' ')
        builder.append('@').append(cleaned).append(' ')
        return builder.toString()
    }

    private fun score(path: String, query: String): Int? {
        val lowerPath = path.lowercase()
        val fileName = lowerPath.substringAfterLast('/')
        return when {
            lowerPath.startsWith(query) -> 0
            fileName.startsWith(query) -> 1
            lowerPath.split('/').any { it.startsWith(query) } -> 2
            isSubsequence(fileName, query) -> 3
            isSubsequence(lowerPath, query) -> 4
            else -> null
        }
    }

    private fun isSubsequence(value: String, query: String): Boolean {
        if (query.isEmpty()) return true
        var queryIndex = 0
        for (char in value) {
            if (char == query[queryIndex]) {
                queryIndex += 1
                if (queryIndex == query.length) return true
            }
        }
        return false
    }

    private fun isSymbolicLink(file: File): Boolean = runCatching {
        Files.isSymbolicLink(file.toPath())
    }.getOrDefault(false)
}
