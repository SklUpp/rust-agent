package dev.aragent.core.chatui

import androidx.compose.runtime.Immutable

/*
 * Grep/web output parsing and display helpers extracted from
 * ToolPresentation.kt (Wave 3 decomposition slice K4, scout
 * EffectiveMagpie): pure functions; internal visibility is module-wide
 * in Kotlin, so the move changes zero call sites. Public
 * [isContextToolName]/[CONTEXT_TOOL_NAMES] delegate to
 * ToolRendererRegistry.
 */

private data class GrepLineParts(val file: String, val no: String, val marker: String, val text: String)

private val GREP_LINE_REGEX = Regex("""^(.+?)[:\-](\d+)([:\-])\s?(.*)$""")

private fun parseGrepLine(line: String): GrepLineParts? {
    val match = GREP_LINE_REGEX.find(line) ?: return null
    val (file, no, marker, text) = match.destructured
    if (file.isBlank()) return null
    return GrepLineParts(file, no, marker, text)
}

/** One grep match line under its file header. */
@Immutable
internal data class GrepMatch(val lineNo: String, val marker: String, val text: String)

/** Grep matches for one file, in output order. */
@Immutable
internal data class GrepFileGroup(val file: String, val matches: List<GrepMatch>)

/** Grep output parsed into per-file groups plus non-matching trailer
 *  lines. Engine lines are `path:line: content` (context lines use
 *  `path-line- content`); anything else is trailer kept verbatim. */
@Immutable
internal data class GrepGroups(val groups: List<GrepFileGroup>, val trailer: List<String>)

internal fun grepGroupsOf(text: String): GrepGroups {
    val byFile = LinkedHashMap<String, MutableList<GrepMatch>>()
    val trailer = ArrayList<String>()
    for (line in text.lineSequence()) {
        val parts = parseGrepLine(line)
        if (parts == null) {
            if (line.isNotBlank()) trailer += line
        } else {
            byFile.getOrPut(parts.file) { ArrayList() } += GrepMatch(parts.no, parts.marker, parts.text)
        }
    }
    return GrepGroups(
        groups = byFile.entries.map { (file, matches) -> GrepFileGroup(file, matches.toList()) },
        trailer = trailer,
    )
}

private val AST_GREP_MATCH_REGEX = Regex("""^([* ])(\d+)\|(.*)$""")

/** Ast-grep output parsed into per-file groups plus trailer lines,
 *  mirroring the backend rendering: a `path:` header line, `*LINE|text`
 *  match rows, continuation rows ` LINE|text`, and `  meta: ...` lines
 *  after a match. Meta lines, blank separators (dropped), notices
 *  (e.g. the result-limit line), and the whole `Parse issues:` block
 *  go to the trailer verbatim. A single-file search has no header:
 *  its matches group under the empty key "". */
internal fun astGrepGroupsOf(text: String): GrepGroups {
    val byFile = LinkedHashMap<String, MutableList<GrepMatch>>()
    val trailer = ArrayList<String>()
    if (text.isEmpty()) return GrepGroups(emptyList(), emptyList())
    val lines = text.lineSequence().toList()
    fun nextNonBlankIsMatch(from: Int): Boolean {
        for (index in from until lines.size) {
            val candidate = lines[index]
            if (candidate.isBlank()) continue
            return AST_GREP_MATCH_REGEX.matchEntire(candidate) != null
        }
        return false
    }
    var currentFile = ""
    var inParseIssues = false
    for ((index, line) in lines.withIndex()) {
        val match = AST_GREP_MATCH_REGEX.matchEntire(line)
        val isPathHeader = line.endsWith(":") && !line.startsWith(" ") && !line.startsWith("*") &&
            nextNonBlankIsMatch(index + 1)
        when {
            line.isBlank() -> Unit
            line.trim().startsWith("Parse issues:", ignoreCase = true) -> {
                inParseIssues = true
                trailer += line
            }
            // A parse-issues block ends where the next root's match row
            // or path header starts; without this reset, later roots'
            // matches are swallowed into the trailer.
            inParseIssues && match == null && !isPathHeader -> trailer += line
            line.startsWith("  meta:") -> trailer += line
            match != null -> {
                inParseIssues = false
                byFile.getOrPut(currentFile) { ArrayList() } +=
                    GrepMatch(match.groupValues[2], match.groupValues[1], match.groupValues[3])
            }
            isPathHeader -> {
                inParseIssues = false
                currentFile = line.trim().removeSuffix(":")
            }
            else -> trailer += line
        }
    }
    return GrepGroups(
        groups = byFile.entries.map { (file, matches) -> GrepFileGroup(file, matches.toList()) },
        trailer = trailer,
    )
}

/** Whether the expanded grep body hides its single per-file header
 *  because the card header already shows the searched path (single-file
 *  grep: header `pattern in src/a.kt`, body lists the matches directly). */
internal fun shouldHideGrepGroupHeader(groupCount: Int, file: String, searchPath: String?): Boolean {
    if (groupCount != 1) return false
    // Single-file ast_grep output has no path header; the group key is ""
    // and the card header already carries the searched path.
    if (file.isBlank()) return true
    if (searchPath == null) return false
    return normalizeGrepPath(file) == normalizeGrepPath(searchPath)
}

private fun normalizeGrepPath(path: String): String =
    path.trim().removePrefix("./").trimEnd('/')

private val WEB_SEARCH_SOURCE_LINE_REGEX = Regex("""^\[\d+\]\s""")

/** Number of source blocks (`[N] Title`) in web_search output; 0 when none. */
internal fun webSearchSourceCount(text: String): Int =
    text.lineSequence().count { WEB_SEARCH_SOURCE_LINE_REGEX.containsMatchIn(it.trim()) }

/** Structured `web_search` sources from engine `details.sources`:
 *  `[{title, url, snippet}]`. Entries without a non-blank string `url`
 *  are dropped (malformed shapes skip, never throw); missing `title`
 *  falls back to the URL and missing `snippet` to "". */
internal fun webSourcesOf(root: JsonValue.Obj?): List<WebSource> {
    val items = root?.arrayFieldOf("sources") ?: return emptyList()
    return items.mapNotNull { item ->
        val entry = item as? JsonValue.Obj ?: return@mapNotNull null
        val url = entry.stringFieldOf("url")?.trim().orEmpty()
        if (url.isEmpty()) return@mapNotNull null
        // Only http(s) sources render (non-clickable text rows); any
        // other scheme is dropped so it can never reach a UriHandler.
        val lowerUrl = url.lowercase()
        if (!lowerUrl.startsWith("http://") && !lowerUrl.startsWith("https://")) {
            return@mapNotNull null
        }
        val title = entry.stringFieldOf("title")?.trim()?.takeIf { it.isNotEmpty() } ?: url
        val snippet = entry.stringFieldOf("snippet")?.trim().orEmpty()
        WebSource(title = title, url = url, snippet = snippet)
    }
}

/** Highlightable grep query: the literal `pattern` arg when it contains
 *  no regex syntax, so substring spans match the visible text exactly. */
internal fun grepQueryOf(args: Map<String, JsonValue>?, tool: ToolRun): String? {
    val pattern = verbatimStringArg(args, "pattern", "pat", "query")
        ?: partialStringField(tool.args, "pattern", "pat", "query")
        ?: partialStringField(tool.argsPreview, "pattern", "pat", "query")
        ?: return null
    if (pattern.isBlank()) return null
    val regexChars = "\\^$.|?*+()[]{}"
    return pattern.takeIf { candidate -> candidate.none { it in regexChars } }
}

/** Non-overlapping literal occurrence ranges of [query] in [text]
 *  (case-sensitive, mirroring engine grep semantics); empty for a
 *  blank query. */
internal fun highlightRanges(text: String, query: String?): List<IntRange> {
    if (query.isNullOrBlank() || text.isEmpty()) return emptyList()
    val ranges = ArrayList<IntRange>()
    var from = 0
    while (from < text.length) {
        val hit = text.indexOf(query, from, ignoreCase = false)
        if (hit < 0) break
        ranges += hit until (hit + query.length)
        from = hit + query.length
    }
    return ranges
}

/**
 * Grep truncation notice emitted by the host (`file_search.rs`
 * `GREP_OUTPUT_TRUNCATED_MARKER`, Wave 3 W3-TRUNC+MARKER) — keep both
 * sides in sync; the card hides this host-only line.
 */
internal const val GREP_OUTPUT_TRUNCATED_MARKER = "[grep output truncated]"

/** Host-internal grep diagnostics (scan caps, oversized reads, per-file
 *  match caps, unreadable skips, past-the-end pagination) are model-facing
 *  only; the card shows its own truncation footer instead, so these lines
 *  are dropped from the visible body/trailer (user QA). */
internal fun isGrepTechnicalNotice(line: String): Boolean {
    val text = line.trim()
    // Inline `No matches found (N file(s) skipped: unreadable)` keeps the
    // user-facing no-match message; [cleanGrepLine] strips only the suffix.
    if (text.startsWith("No matches found") && text.contains("file(s) skipped: unreadable")) return false
    return (text.startsWith("[searched first ") && text.endsWith("file(s)]")) ||
        text.startsWith("[Search limit reached") ||
        text.startsWith("Search limit reached (") ||
        (text.startsWith("[") && text.contains("file(s) capped at ")) ||
        text.contains("file(s) skipped: unreadable") ||
        text.startsWith("Skipped missing paths:") ||
        text == GREP_OUTPUT_TRUNCATED_MARKER ||
        text.contains("grep timeout") ||
        (text.startsWith("No more results (") && text.contains("skip="))
}

/** Visible form of one grep trailer line: null when the line is a pure
 *  host diagnostic, otherwise the line with inline technical parentheticals
 *  stripped (`No matches found (N file(s) skipped: unreadable)`). */
internal fun cleanGrepLine(line: String): String? {
    if (isGrepTechnicalNotice(line)) return null
    val trimmed = line.trim()
    if (trimmed.startsWith("No matches found") && trimmed.contains("file(s) skipped: unreadable")) {
        return trimmed.replace(GREP_INLINE_SKIPPED_REGEX, "").trim()
    }
    return line
}

internal fun stripGrepTechnicalNotices(text: String): String =
    text.lineSequence().mapNotNull(::cleanGrepLine).joinToString("\n").trimEnd()

/** Grep output grouped by file as a tree (OMP style): file headers with
 *  `├─`/`└─`, matches indented under their file, host trailer lines
 *  (`[...]`, notices) kept verbatim after the groups except the technical
 *  host diagnostics ([isGrepTechnicalNotice]). Presentation only; returns
 *  null when no line parses as a match so callers show filtered raw output. */
internal fun grepTreeText(text: String): String? {
    val parsed = grepGroupsOf(text)
    if (parsed.groups.isEmpty()) return null
    val lines = ArrayList<String>()
    parsed.groups.forEachIndexed { fileIndex, group ->
        val lastFile = fileIndex == parsed.groups.lastIndex
        lines += "${if (lastFile) "└─" else "├─"} ${group.file}"
        val prefix = if (lastFile) "   " else "│  "
        group.matches.forEach { lines += "$prefix${it.lineNo}${it.marker} ${it.text}" }
    }
    lines += parsed.trailer.mapNotNull(::cleanGrepLine)
    return lines.joinToString("\n")
}

/** Tools that only gather context (read/glob/grep family). */
fun isContextToolName(name: String): Boolean = ToolRendererRegistry.isContextTool(name)

val CONTEXT_TOOL_NAMES: Set<String> = ToolRendererRegistry.contextToolNames
