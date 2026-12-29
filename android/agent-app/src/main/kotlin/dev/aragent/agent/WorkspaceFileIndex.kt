package dev.aragent.agent

import java.io.File

/**
 * Standalone workspace file index for `@` autocomplete: relpaths of
 * workspace files (hidden dirs skipped, depth/file caps), cached per
 * root and fuzzy-filtered per query. No `:core:data` dependency; the
 * app process reads its own app-private workspace directory.
 */
class WorkspaceFileIndex {

    @Volatile
    private var cachedRoot: String? = null

    @Volatile
    private var cachedPaths: List<String> = emptyList()

    private val lock = Any()

    /** Fuzzy suggestions for [query] under [root] (max [MAX_SUGGESTIONS]). */
    fun suggestions(root: String, query: String): List<String> {
        val paths = if (root.isBlank()) emptyList() else pathsFor(root)
        return if (query.isBlank()) {
            paths.take(MAX_SUGGESTIONS)
        } else {
            paths
                .mapNotNull { path -> fuzzyScore(path, query)?.let { score -> path to score } }
                .sortedByDescending { it.second }
                .take(MAX_SUGGESTIONS)
                .map { it.first }
        }
    }

    private fun pathsFor(root: String): List<String> {
        if (cachedRoot == root) return cachedPaths
        return synchronized(lock) {
            if (cachedRoot != root) {
                val collected = mutableListOf<String>()
                val rootFile = File(root)
                if (rootFile.isDirectory) {
                    rootFile.walkTopDown()
                        .maxDepth(MAX_DEPTH)
                        .onEnter { dir -> dir == rootFile || !dir.name.startsWith(".") }
                        .filter { it.isFile }
                        .take(MAX_FILES)
                        .forEach { file ->
                            collected.add(
                                file.relativeTo(rootFile).path.replace(File.separatorChar, '/'),
                            )
                        }
                }
                collected.sort()
                cachedPaths = collected
                cachedRoot = root
            }
            cachedPaths
        }
    }

    companion object {
        const val MAX_DEPTH = 6
        const val MAX_FILES = 4000
        const val MAX_SUGGESTIONS = 8
    }
}

/** Fuzzy score weights (see [fuzzyScore]). */
private const val SCORE_BASE = 10
private const val SCORE_STREAK_STEP = 5
private const val SCORE_BASENAME_BONUS = 15

/** Sequence-code index before any hit (first hit never extends a streak). */
private const val NO_PREVIOUS_HIT = -2

/**
 * Subsequence fuzzy score: null when [query] is not a subsequence of
 * [path] (case-insensitive); higher is better. Contiguous runs and
 * basename matches score higher than scattered matches.
 */
fun fuzzyScore(path: String, query: String): Int? {
    if (query.isEmpty()) return 0
    // (single other exit below: matched score or null)
    val haystack = path.lowercase()
    val needle = query.lowercase()
    var score = 0
    var streak = 0
    var qi = 0
    var lastHit = NO_PREVIOUS_HIT
    for ((index, ch) in haystack.withIndex()) {
        if (qi >= needle.length) break
        if (ch == needle[qi]) {
            streak = if (index == lastHit + 1) streak + 1 else 0
            score += SCORE_BASE + streak * SCORE_STREAK_STEP
            lastHit = index
            qi++
        }
    }
    // Basename hits beat deep-path-only hits at equal scatter.
    val baseStart = haystack.lastIndexOf('/') + 1
    return if (qi < needle.length) {
        null
    } else {
        if (lastHit >= baseStart && baseStart > 0) score += SCORE_BASENAME_BONUS
        score
    }
}
