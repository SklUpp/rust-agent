package dev.aragent.core.chatui
import androidx.compose.runtime.compositionLocalOf

/** Char budget for the single collapsed input line (variant A). */
private const val COLLAPSED_INPUT_MAX_CHARS = 52

/**
 * Middle-truncate [text] to at most [maxChars]: head ~60% + `…` + tail ~40%
 * (OMP middle-truncation principle, edit/renderer.ts:243-256). For
 * path-like text the tail is extended (head shrunk) so the file extension
 * (`.ext` after the last `/`) survives whole. No-op when already short.
 */
internal fun middleTruncate(text: String, maxChars: Int = COLLAPSED_INPUT_MAX_CHARS): String {
    if (maxChars < 4 || text.length <= maxChars) return text
    val budget = maxChars - 1 // reserve the ellipsis
    var headLen = (budget * 0.6).toInt()
    var tailLen = budget - headLen
    val lastSlash = text.lastIndexOf('/')
    val lastDot = text.lastIndexOf('.')
    val extStart = if (lastDot > lastSlash && lastDot > 0 && lastDot < text.length - 1 &&
        text.substring(lastDot + 1).none { it.isWhitespace() || it == '/' }
    ) lastDot else -1
    if (extStart >= 0) {
        val extLen = text.length - extStart
        if (extLen > tailLen) {
            tailLen = extLen.coerceAtMost(budget - 1)
            headLen = budget - tailLen
        }
    }
    return text.substring(0, headLen) + "…" + text.substring(text.length - tailLen)
}
/** End-truncate [text] to at most [maxChars] (`head…`): the ellipsis is
 *  always trailing, never leading. Used for the todo segment so a long
 *  task/phase line keeps its start instead of a middle-cut head+tail. */
internal fun endTruncate(text: String, maxChars: Int = COLLAPSED_INPUT_MAX_CHARS): String {
    if (maxChars < 1 || text.length <= maxChars) return text
    if (maxChars == 1) return "…"
    return text.take(maxChars - 1) + "…"
}
/** Workspace root for display-relative paths in tool headers; "" = unknown. */
val LocalWorkspaceRoot = compositionLocalOf { "" }

/** Strips a leading workspace root (plus separator) for display. */
internal fun String.withoutWorkspaceRoot(root: String): String {
    if (root.isBlank()) return this
    val prefix = root.trimEnd('/')
    if (prefix.isEmpty()) return this
    return when {
        startsWith("$prefix/") -> removePrefix("$prefix/")
        this == prefix -> ""
        else -> this
    }
}

internal sealed interface JsonValue {
    data class Str(val value: String) : JsonValue
    data class Scalar(val value: String) : JsonValue
    data class Arr(val items: List<JsonValue>) : JsonValue
    data class Obj(val entries: Map<String, JsonValue>) : JsonValue
}

internal class ToolJsonParser(private val source: String) {
    private var pos = 0

    fun parse(): JsonValue? {
        skipWs()
        if (pos >= source.length || source[pos] != '{') return null
        val value = parseValue() ?: return null
        skipWs()
        return if (pos == source.length) value else null
    }

    private fun parseValue(): JsonValue? {
        skipWs()
        if (pos >= source.length) return null
        return when (source[pos]) {
            '{' -> parseObject()
            '[' -> parseArray()
            '"' -> parseString()?.let { JsonValue.Str(it) }
            't' -> if (source.startsWith("true", pos)) {
                pos += 4
                JsonValue.Scalar("true")
            } else {
                null
            }
            'f' -> if (source.startsWith("false", pos)) {
                pos += 5
                JsonValue.Scalar("false")
            } else {
                null
            }
            'n' -> if (source.startsWith("null", pos)) {
                pos += 4
                JsonValue.Scalar("null")
            } else {
                null
            }
            else -> parseNumber()
        }
    }

    private fun parseObject(): JsonValue? {
        pos++
        skipWs()
        val entries = linkedMapOf<String, JsonValue>()
        if (pos < source.length && source[pos] == '}') {
            pos++
            return JsonValue.Obj(entries)
        }
        while (pos < source.length) {
            skipWs()
            if (pos >= source.length || source[pos] != '"') return null
            val key = parseString() ?: return null
            skipWs()
            if (pos >= source.length || source[pos] != ':') return null
            pos++
            val value = parseValue() ?: return null
            entries[key] = value
            skipWs()
            if (pos >= source.length) return null
            when (source[pos]) {
                ',' -> pos++
                '}' -> {
                    pos++
                    return JsonValue.Obj(entries)
                }
                else -> return null
            }
        }
        return null
    }

    private fun parseArray(): JsonValue? {
        pos++
        skipWs()
        val items = ArrayList<JsonValue>()
        if (pos < source.length && source[pos] == ']') {
            pos++
            return JsonValue.Arr(items)
        }
        while (pos < source.length) {
            val value = parseValue() ?: return null
            items += value
            skipWs()
            if (pos >= source.length) return null
            when (source[pos]) {
                ',' -> pos++
                ']' -> {
                    pos++
                    return JsonValue.Arr(items)
                }
                else -> return null
            }
        }
        return null
    }

    private fun parseString(): String? {
        if (pos >= source.length || source[pos] != '"') return null
        pos++
        val builder = StringBuilder()
        while (pos < source.length) {
            val char = source[pos++]
            when (char) {
                '"' -> return builder.toString()
                '\\' -> {
                    if (pos >= source.length) return null
                    when (val escaped = source[pos++]) {
                        '"' -> builder.append('"')
                        '\\' -> builder.append('\\')
                        '/' -> builder.append('/')
                        'b' -> builder.append('\b')
                        'f' -> builder.append('\u000C')
                        'n' -> builder.append('\n')
                        'r' -> builder.append('\r')
                        't' -> builder.append('\t')
                        'u' -> {
                            if (pos + 4 > source.length) return null
                            val code = source.substring(pos, pos + 4).toIntOrNull(16) ?: return null
                            builder.append(code.toChar())
                            pos += 4
                        }
                        else -> builder.append(escaped)
                    }
                }
                else -> builder.append(char)
            }
        }
        return null
    }

    private fun parseNumber(): JsonValue? {
        val start = pos
        while (pos < source.length) {
            val char = source[pos]
            if (!char.isDigit() && char != '-' && char != '+' && char != '.' && char != 'e' && char != 'E') break
            pos++
        }
        if (pos == start) return null
        return JsonValue.Scalar(source.substring(start, pos))
    }

    private fun skipWs() {
        while (pos < source.length && source[pos].isWhitespace()) pos++
    }
}

internal enum class DiffKind { Added, Removed, Context }

internal data class DiffLine(val text: String, val kind: DiffKind, val number: String? = null)

/** Added/removed line counts of a diff, counted over the rendered lines
 *  (the engine `details` carries no counters; OMP counts the same way). */
internal data class DiffStats(val added: Int, val removed: Int)

internal fun diffStatsOf(lines: List<DiffLine>?): DiffStats =
    DiffStats(
        added = lines?.count { it.kind == DiffKind.Added } ?: 0,
        removed = lines?.count { it.kind == DiffKind.Removed } ?: 0,
    )

/** OMP `formatDiffStatsSuffix` (edit/renderer.ts): ` [+N/−M]` with only the
 *  non-zero parts, empty when the diff adds and removes nothing. */
internal fun formatDiffStatsSuffix(stats: DiffStats): String {
    val parts = ArrayList<String>(2)
    if (stats.added > 0) parts += "+${stats.added}"
    if (stats.removed > 0) parts += "−${stats.removed}"
    return if (parts.isEmpty()) "" else " [${parts.joinToString("/")}]"
}

internal fun formatDiffStatsSuffix(lines: List<DiffLine>?): String =
    formatDiffStatsSuffix(diffStatsOf(lines))

/** True while an `ast_edit` call is only a staged proposal: still
 *  running, or finished with engine `details.applied == false` (the
 *  staging result; applying happens later via `xd://resolve`, whose
 *  own card is a `write`). An applied array / `true`, a missing flag
 *  on a finished call, and every other tool are not proposals. */
internal fun isAstEditProposed(tool: ToolRun): Boolean {
    val normalized = tool.name.lowercase().substringAfter("://").substringAfterLast('/')
    if (normalized != "ast_edit") return false
    if (tool.running) return true
    val root = ToolJsonParser(tool.detailsJson).parse() as? JsonValue.Obj ?: return false
    return (root.entries["applied"] as? JsonValue.Scalar)?.value == "false"
}

/** Header diff segment gate: a proposed `ast_edit` shows `Proposed`
 *  instead of `+A/−R` stats, but only when a diff segment exists. */
internal fun showsProposedDiffSegment(tool: ToolRun, diffLines: List<DiffLine>?): Boolean =
    !diffLines.isNullOrEmpty() && isAstEditProposed(tool)

/** Parse one embedded diff line (`-N:text` plain preview, `-N|text`
 *  numbered, or unnumbered `+text`) to its (kind, number, text);
 *  null for non-diff lines. */
private fun embeddedDiffLine(line: String): Triple<DiffKind, String?, String>? {
    val kind = when (line.firstOrNull()) {
        '+' -> DiffKind.Added
        '-' -> DiffKind.Removed
        ' ' -> DiffKind.Context
        else -> return null
    }
    val rest = line.substring(1)
    val sep = rest.indexOfFirst { it == '|' || it == ':' }
    if (sep > 0) {
        val number = rest.substring(0, sep)
        if (number.all(Char::isDigit)) {
            return Triple(kind, number, rest.substring(sep + 1))
        }
    }
    return Triple(kind, null, rest)
}

/** Drop lines of [text] that re-render [diffLines] verbatim (plain
 *  `-N:text` preview lines, numbered `-N|text` lines, or the exact
 *  unnumbered rendering), so a diff carried in both the tool output
 *  and `details.diff` (ast_edit staging) renders once, last, from
 *  [diffLines]. Non-diff lines (preamble, file headers, trailers)
 *  survive; [text] is returned unchanged when nothing matches. Lines of
 *  a `Parse issues:` section (error lines starting `- <error>`) are never stripped: they are diagnostics, not diff rows. */
internal fun stripEmbeddedDiffLines(text: String, diffLines: List<DiffLine>): String {
    if (text.isEmpty() || diffLines.isEmpty()) return text
    val keys = diffLines.mapTo(HashSet()) { Triple(it.kind, it.number, it.text) }
    val kept = ArrayList<String>()
    var droppedAny = false
    var inParseIssues = false
    for (line in splitVerbatimLines(text)) {
        if (line.trim().startsWith("Parse issues:", ignoreCase = true)) inParseIssues = true
        if (!inParseIssues && embeddedDiffLine(line) in keys) {
            droppedAny = true
        } else {
            kept += line
        }
    }
    return if (droppedAny) kept.joinToString("\n") else text
}

internal data class ToolPresentation(
    val header: String,
    val inputText: String,
    val outputText: String,
    val diffLines: List<DiffLine>?,
    val primaryText: String,
    /** Variant A single semantic input line for the collapsed card. */
    val collapsedInput: String,
    val argsText: String,
    /** Expanded payload only (write content / think thoughts / eval code /
     *  apply_patch input without a synthesized diff); "" otherwise.
     *  Metadata that is not the payload lives in [factsLines]. */
    /** Full untruncated expanded target line; "" = none. Bash carries the
     *  `$ ` copy-text prefix; ast_edit joins its `paths` (see
     *  [targetLinePresentation]). */
    val targetLine: String = "",
    /** Full raw command/code for the expanded header content row (bash/
     *  shell `command`, eval `code` then `command`); "" for other tools
     *  and when no command parses. Multi-line text stays verbatim. */
    val fullCommand: String = "",
    /** Read body line: `<path>:<start>-<end>` (range omitted when
     *  unknown); "" for non-read tools or when no path resolves. */
    val readBodyLine: String = "",
    /** Scalar non-default metadata facts shown as header segments after
     *  the collapsed input (`key: value` segments); empty = none. */
    val factsLines: List<String> = emptyList(),
    /** Bold header name segment (includes the trailing `:` for colon
     *  tools when a first segment follows); "" only for manually
     *  constructed presentations. */
    val headerName: String = "",
    /** Ordered header segments after [headerName], before [factsLines];
     *  joined by single spaces (OMP grammar) and mirrored 1:1 in
     *  [headerTokens] with their coloring kind. */
    val headerSegments: List<String> = emptyList(),
    val headerFirstJoiner: String = " ",
    /** Typed header tokens parallel to [headerSegments] for coloring:
     *  [HeaderTokenKind.Value] args vs [HeaderTokenKind.Meta] facts/counts. */
    val headerTokens: List<HeaderToken> = emptyList(),
    /** Raw bash/shell `cwd` arg ("" = none); header renders it as a dim
     *  `cd <dir> &&` prefix when it differs from the workspace root. */
    val commandCwd: String = "",
    /** Normalized titles completed before this todo call (see
     *  [todoLineState]); empty for non-todo tools. */
    val todoBeforeDoneTitles: Set<String> = emptySet(),
    /** Todo body counter line counts; null for non-todo tools or when
     *  no task state is countable from details/body. */
    val todoCounts: TodoCounts? = null,
    val images: List<ToolImageBlock> = emptyList(),
    /** Grep matches grouped by file (expanded view); empty for non-grep
     *  tools or unparseable output. */
    val grepGroups: List<GrepFileGroup> = emptyList(),
    /** Grep query substring highlighted in expanded matches; null when
     *  the pattern is unknown or is a regex fragment. */
    val grepQuery: String? = null,
    /** Grep `path` arg (raw, "." dropped); drives single-file header
     *  dedupe in [shouldHideGrepGroupHeader]. Null for other tools. */
    val grepPath: String? = null,
    /** Non-matching trailer lines of grep output (notices, counts),
     *  rendered verbatim under the groups in the expanded view. */
    val grepTrailer: List<String> = emptyList(),
)

internal fun buildToolPresentation(
    tool: ToolRun,
    readFilesLabel: (Int) -> String = { count -> if (count == 1) "1 file" else "$count files" },
    grepMatchesLabel: (Int) -> String = { count -> if (count == 1) "1 match" else "$count matches" },
    grepSkippedLabel: (Int) -> String = { count -> "$count skipped" },
): ToolPresentation {
    val toolName = tool.name.lowercase()
    val args = parseToolArgs(tool.args)
    val hasDiffArgs = args?.let { parsed ->
        listOf("oldText", "old_string", "old_text", "old", "oldStr", "newText", "new_string", "new_text", "new", "newStr")
            .any { key -> parsed.containsKey(key) }
    } == true
    val isDiffEdit = toolName == "edit" &&
        (hasDiffArgs || tool.editContextBefore.isNotBlank() || tool.editContextAfter.isNotBlank())
    // Engine details.diff (numbered `-12|old`/`+13|new`/` 12|ctx` lines)
    // wins over the args-synthesized diff when present.
    val detailsDiff = detailsDiffLines(tool.detailsJson)
    // ast_edit carries no details.diff: its visual diff comes from the
    // embedded `-N:text`/`+N:text` output lines (engine model lines),
    // falling back to structured details.changes before/after pairs.
    val astEditDiff = if (toolName == "ast_edit" && detailsDiff == null) {
        astEditDiffLines(tool.detailsJson, tool.output)
    } else {
        null
    }
    val synthesizeDiff = isDiffEdit || detailsDiff == null && astEditDiff == null && toolName in setOf("apply_patch", "ast_edit") &&
        (hasDiffArgs || tool.editContextBefore.isNotBlank() || tool.editContextAfter.isNotBlank())
    val rawDiffLines = detailsDiff ?: astEditDiff ?: if (synthesizeDiff) buildEditDiffLines(tool, args) else null
    // While the tool still streams, trailing removals/`@@` headers are
    // partial hunks whose additions have not arrived yet; showing them
    // flashes removals that may vanish (OMP stabilizeStreamingPreviews).
    val allDiffLines = if (tool.running && rawDiffLines != null) {
        stabilizeStreamingDiffLines(rawDiffLines)
    } else {
        rawDiffLines
    }
    val failedEdit = isDiffEdit && tool.isError && !tool.isBenignSkip()
    val partialPreview = partialArgsPreviewText(tool)
    val inputText = when {
        partialPreview != null -> partialPreview
        toolName == "bash" -> verbatimStringArg(args, "command") ?: tool.args
        toolName == "write" -> verbatimStringArg(args, "content") ?: tool.args
        isDiffEdit || allDiffLines != null -> allDiffLines.orEmpty().joinToString("\n") { line ->
            val num = line.number?.let { "$it|" } ?: ""
            when (line.kind) {
                DiffKind.Added -> "+$num${line.text}"
                DiffKind.Removed -> "-$num${line.text}"
                DiffKind.Context -> " $num${line.text}"
            }
        }
        else -> tool.args
    }
    val hasPartialOutput = tool.running && tool.partialOutput.isNotEmpty()
    val outputText = if (hasPartialOutput) {
        // Live partial output while the tool runs (engine `tool.update`
        // deltas accumulated by the VM): the collapsed (and expanded)
        // preview shows it, tail-scrolled, until the final output
        // lands and supersedes it.
        tool.partialOutput
    } else if (
        (toolName == "write" || toolName == "edit") &&
            tool.output.trim().equals("ok", ignoreCase = true)
    ) {
        ""
    } else {
        tool.output
    }
    val todoText = if (toolName == "todo") todoExpandedText(tool.detailsJson, args, tool.args) else null
    val detailsPath = detailsStringField(tool.detailsJson, "path", "file_path", "file", "filename")
    val collapsedInput = collapsedInputLine(
        toolName = toolName,
        args = args,
        tool = tool,
        detailsPath = detailsPath,
    )
    val readPathHint = detailsPath
        ?: verbatimStringArg(args, "path", "file_path", "file", "filename")
    // Expanded header content row source: raw command/code verbatim
    // (never the whitespace-collapsed [collapsedInput]).
    val fullCommand = when (toolName) {
        "bash", "shell" -> verbatimStringArg(args, "command")
            ?: partialStringField(tool.args, "command")
            ?: partialStringField(tool.argsPreview, "command")
            ?: ""
        "eval" -> verbatimStringArg(args, "code", "command")
            ?: partialStringField(tool.args, "code", "command")
            ?: partialStringField(tool.argsPreview, "code", "command")
            ?: ""
        else -> ""
    }
    val primaryText = when {
        todoText != null -> todoText
        toolName == "todo" -> withoutTodoProgressOnlyLines(outputText)
        failedEdit -> inputText
        partialPreview != null && !hasPartialOutput -> partialPreview
        toolName == "think" && outputText.trim().let { it.length >= 3 && it.all { c -> c == '-' } } -> ""
        toolName == "write" -> stripWriteSuccessSentence(outputText)
        toolName == "read" -> stripReadSnapshotHeader(outputText, readPathHint)
        toolName == "grep" -> grepTreeText(outputText) ?: stripGrepTechnicalNotices(outputText)
        toolName == "ask" -> askBodyText(args, tool) ?: outputText
        toolName == "web_search" && tool.isError && outputText.isBlank() ->
            detailsStringField(tool.detailsJson, "error", "message", "error_message", "errorMessage").orEmpty()
        else -> outputText
    }
    val todoPrimaryText = if (toolName == "todo") dedentTodoLines(primaryText) else primaryText
    val argsText = payloadPresentation(
        toolName = toolName,
        args = args,
        hasDiff = isDiffEdit || allDiffLines != null,
    )
    val targetLine = targetLinePresentation(
        toolName = toolName,
        args = args,
        collapsedInput = collapsedInput,
    )
    // Body dedupe (bash/shell only): some shells echo the invocation as
    // the first output line (`$ ls`); drop it when it repeats the target
    // line. Other tools keep their first line even when it equals the
    // path/target (a file may legitimately start with it). Applies to
    // primaryText only — diff lines / grep groups are untouched.
    val dedupedPrimaryText = if (toolName == "bash" || toolName == "shell") {
        val newlineIndex = todoPrimaryText.indexOf('\n')
        val firstLine = (if (newlineIndex < 0) todoPrimaryText else todoPrimaryText.substring(0, newlineIndex)).trim()
        if (firstLine.isNotEmpty() && firstLine == targetLine.trim()) {
            if (newlineIndex < 0) "" else todoPrimaryText.substring(newlineIndex + 1)
        } else {
            todoPrimaryText
        }
    } else {
        todoPrimaryText
    }
    // Diff dedupe: when the tool output itself embeds the diff (ast_edit
    // staging prints plain `-N:text` lines AND ships numbered
    // `details.diff`), drop the embedded copy so the expanded preview
    // renders the diff once, last, from diffLines.
    val singleDiffPrimaryText = if (allDiffLines.isNullOrEmpty()) {
        dedupedPrimaryText
    } else {
        stripEmbeddedDiffLines(dedupedPrimaryText, allDiffLines)
    }
    val readBodyLine = if (toolName == "read") {
        readBodyLineOf(args, readPathHint, collapsedInput, outputText, singleDiffPrimaryText)
    } else {
        ""
    }
    val factsLines = factsPresentation(
        toolName = toolName,
        args = args,
        collapsedInput = collapsedInput,
        detailsJson = tool.detailsJson,
    )
    val displayName = toolDisplayName(toolName)
    val grepParsed = if (toolName == "grep") grepGroupsOf(outputText) else null
    val headerParts = headerPartsPresentation(
        toolName = toolName,
        displayName = displayName,
        args = args,
        tool = tool,
        collapsedInput = collapsedInput,
        targetLine = targetLine,
        outputText = outputText,
        grepMatchCount = grepParsed?.groups?.sumOf { it.matches.size } ?: 0,
        readFilesLabel = readFilesLabel,
        grepMatchesLabel = grepMatchesLabel,
        grepSkippedLabel = grepSkippedLabel,
    )
    val header = renderHeaderPlain(headerParts.name, headerParts.segments, headerParts.firstJoiner) +
        formatDiffStatsSuffix(allDiffLines)
    val todoBeforeDoneTitles = if (toolName == "todo") {
        computeTodoBeforeDoneTitles(tool, args, singleDiffPrimaryText)
    } else {
        emptySet()
    }
    val todoCounts = if (toolName == "todo") {
        todoCountsOf(tool.detailsJson, singleDiffPrimaryText, todoBeforeDoneTitles)
    } else {
        null
    }
    return ToolPresentation(
        header = header,
        inputText = inputText,
        outputText = outputText,
        diffLines = allDiffLines,
        primaryText = singleDiffPrimaryText,
        collapsedInput = collapsedInput,
        argsText = argsText,
        targetLine = targetLine,
        fullCommand = fullCommand,
        readBodyLine = readBodyLine,
        factsLines = factsLines,
        headerName = headerParts.name,
        headerSegments = headerParts.segments,
        headerFirstJoiner = headerParts.firstJoiner,
        headerTokens = headerParts.tokens(),
        commandCwd = if (toolName == "bash" || toolName == "shell") {
            verbatimStringArg(args, "cwd")?.trim() ?: ""
        } else {
            ""
        },
        todoCounts = todoCounts,
        todoBeforeDoneTitles = todoBeforeDoneTitles,
        images = if ("\"images\"" in tool.detailsJson) toolImagesFromDetails(tool.detailsJson) else emptyList(),
        grepGroups = grepParsed?.groups ?: emptyList(),
        grepQuery = if (toolName == "grep") grepQueryOf(args, tool) else null,
        grepPath = if (toolName == "grep") {
            verbatimStringArg(args, "path")?.trim()?.takeIf { it.isNotEmpty() && it != "." }
        } else {
            null
        },
        grepTrailer = grepParsed?.trailer?.mapNotNull(::cleanGrepLine) ?: emptyList(),
    )
}

/** Header verb for a tool: plain names capitalized as before; `xd://` names
 *  strip the scheme and humanize the last path segment (underscores/hyphens
 *  to spaces, first letter capitalized), e.g. `xd://resolve` -> `Resolve`,
 *  `xd://demo_tools/do_thing` -> `Do thing`. The card target segment still
 *  comes from the existing collapsed-input logic. */
internal fun toolDisplayName(toolName: String): String {
    if (!toolName.contains("://")) {
        return when {
            toolName.equals("ast_grep", ignoreCase = true) -> "AstGrep"
            toolName.equals("ast_edit", ignoreCase = true) -> "AstEdit"
            else -> toolName.replaceFirstChar { it.uppercase() }
        }
    }
    val lastSegment = toolName.substringAfter("://").substringAfterLast('/')
    val humanized = lastSegment.replace('_', ' ').replace('-', ' ').trim()
    return humanized.ifBlank { toolName }.replaceFirstChar { it.uppercase() }
}

/** Coloring class of a header segment: argument values render plain,
 *  meta segments (counts, flags, facts) render dim. */
internal enum class HeaderTokenKind { Value, Meta }

internal data class HeaderToken(val text: String, val kind: HeaderTokenKind)

/** Header parts of the tool card: bold [HeaderParts.name] (with a
 *  trailing `:` for colon tools when segments follow), ordered
 *  [HeaderParts.segments] joined by single spaces, and parallel
 *  coloring kinds mirrored as [HeaderParts.tokens] (`Value` args vs
 *  `Meta` counts/flags). Per-tool schemes: edit/apply_patch/ast_edit/
 *  write `Name: <relpath>`; read `Read (<n> file/files)` (no path);
 *  glob `Glob: <pattern> <count?> <relpath?>`; bash/shell
 *  `Bash: $ <cmd>`; grep `Grep: <pattern> in <relpath?> <matches?>
 *  <skipped?>`; ast_grep `AstGrep: <pattern> <relpath?>`;
 *  eval `Eval: <language>`; todo `Todo: <current item>`; think
 *  name only; web_search/web_fetch `Name: <query|url>`; default
 *  `Name: <target>` when a target exists, else `Name`. Glob's count is
 *  the non-blank output lines; grep's is the parsed match count. */
internal data class HeaderParts(
    val name: String,
    val segments: List<String> = emptyList(),
    val firstJoiner: String = " ",
    /** Parallel coloring classes for [segments]; missing = Value. */
    val kinds: List<HeaderTokenKind> = emptyList(),
) {
    fun tokens(): List<HeaderToken> =
        segments.mapIndexed { index, text -> HeaderToken(text, kinds.getOrElse(index) { HeaderTokenKind.Value }) }
}

/** Plain rendering of header parts (no diff suffix, no facts): segments
 *  separated by single spaces (OMP grammar, no pipe joiner). */
internal fun renderHeaderPlain(name: String, segments: List<String>, firstJoiner: String): String =
    if (segments.isEmpty()) {
        name
    } else {
        name + firstJoiner + segments.joinToString(" ")
    }

internal fun headerPartsPresentation(
    toolName: String,
    displayName: String,
    args: Map<String, JsonValue>?,
    tool: ToolRun,
    collapsedInput: String,
    targetLine: String,
    outputText: String,
    grepMatchCount: Int = 0,
    readFilesLabel: (Int) -> String = { count -> if (count == 1) "1 file" else "$count files" },
    grepMatchesLabel: (Int) -> String = { count -> if (count == 1) "1 match" else "$count matches" },
    grepSkippedLabel: (Int) -> String = { count -> "$count skipped" },
): HeaderParts {
    fun colon(segments: List<String>, firstJoiner: String = " "): HeaderParts =
        if (segments.isEmpty()) HeaderParts(displayName) else HeaderParts("$displayName:", segments, firstJoiner)
    fun colonTokens(tokens: List<HeaderToken>): HeaderParts =
        if (tokens.isEmpty()) HeaderParts(displayName)
        else HeaderParts("$displayName:", tokens.map { it.text }, " ", tokens.map { it.kind })
    fun blank(value: String?): String? = value?.trim()?.takeIf { it.isNotEmpty() }
    fun relPath(value: String?): String? =
        blank(value)?.takeIf { it != "." }
    return when (toolName) {
        "edit", "apply_patch", "ast_edit", "write" -> {
            val target = if (toolName == "ast_edit" && targetLine.isNotBlank()) targetLine else collapsedInput
            colon(listOfNotNull(blank(target)))
        }
        "read" -> {
            val files = (args?.get("files") as? JsonValue.Arr)?.items?.size
                ?: (args?.get("paths") as? JsonValue.Arr)?.items?.size
            val count = files ?: if (collapsedInput.isNotBlank() || targetLine.isNotBlank()) 1 else 0
            if (count > 0) {
                HeaderParts(displayName, listOf("(${readFilesLabel(count)})"), firstJoiner = " ", kinds = listOf(HeaderTokenKind.Meta))
            } else {
                HeaderParts(displayName)
            }
        }
        "glob" -> {
            val count = splitVerbatimLines(outputText).count { it.isNotBlank() && it.trim() != "No files found matching pattern" }
            colonTokens(
                listOfNotNull(
                    (blank(verbatimStringArg(args, "pattern")) ?: blank(collapsedInput))?.let { HeaderToken(it, HeaderTokenKind.Value) },
                    count.takeIf { it > 0 }?.toString()?.let { HeaderToken(it, HeaderTokenKind.Meta) },
                    relPath(verbatimStringArg(args, "path", "file_path", "file", "filename"))?.let { HeaderToken(it, HeaderTokenKind.Value) },
                ),
            )
        }
        "grep" -> {
            val argPattern = blank(verbatimStringArg(args, "pattern"))
            val argPath = relPath(verbatimStringArg(args, "path"))
            val collapsed = blank(collapsedInput)
            val maySplit = argPattern == null && argPath == null
            val pattern = argPattern ?: if (maySplit) collapsed?.substringBefore(" in ") else null
            val path = argPath ?: if (maySplit) relPath(collapsed?.substringAfter(" in ", "")) else null
            val head = listOfNotNull(
                when {
                    pattern != null && path != null -> "$pattern in $path"
                    else -> pattern ?: path
                },
            )
            colonTokens(
                head.map { HeaderToken(it, HeaderTokenKind.Value) } + listOfNotNull(
                    grepMatchCount.takeIf { it > 0 }?.let { HeaderToken(grepMatchesLabel(it), HeaderTokenKind.Meta) },
                    grepSkippedCount(outputText).takeIf { it > 0 }?.let { HeaderToken(grepSkippedLabel(it), HeaderTokenKind.Meta) },
                ),
            )
        }
        "ast_grep" -> colon(
            listOfNotNull(
                blank(verbatimStringArg(args, "pat", "pattern")) ?: blank(collapsedInput),
                relPath(verbatimStringArg(args, "path", "file_path", "file", "filename")),
            ),
        )
        "bash", "shell" -> colon(
            listOfNotNull(blank(collapsedInput)?.let { "$ $it" }),
        )
        "eval" -> colon(
            listOfNotNull(
                blank(verbatimStringArg(args, "language"))
                    ?: blank(collapsedInput),
            ),
        )
        "todo" -> colon(listOfNotNull(blank(todoCurrentItem(tool, args))))
        "think" -> HeaderParts(displayName)
        "web_search" -> colon(
            listOfNotNull(blank(verbatimStringArg(args, "query")) ?: blank(collapsedInput)),
        )
        "web_fetch" -> colon(
            listOfNotNull(
                blank(verbatimStringArg(args, "url", "query")) ?: blank(collapsedInput),
            ),
        )
        else -> {
            val target = toolTargetSummary(toolName, args)
                ?: blank(verbatimStringArg(args, "path", "file_path", "file", "filename", "url", "query", "pattern", "pat", "command"))
                ?: blank(collapsedInput)?.takeIf { !it.contains(": ") }
            colon(listOfNotNull(target))
        }
    }
}

/** Skipped count shown in the grep header, derived from available data
 *  only: the engine grep tool ships no details totals (its result is
 *  plain text), so the count comes from trailer lines — `[N file(s)
 *  skipped: unreadable]`, the pi-agent parenthetical `No matches found
 *  (N file(s) skipped: …)`, and `Skipped missing paths: a, b`. A truncated
 *  match window (`[Search limit reached…]`) carries no numeric total,
 *  so it contributes nothing; 0 = segment omitted. */
internal fun grepSkippedCount(outputText: String): Int {
    var skipped = 0
    for (line in grepGroupsOf(outputText).trailer) {
        val filesMatch = GREP_SKIPPED_COUNT_REGEX.find(line)
        if (filesMatch != null) {
            skipped += filesMatch.groupValues[1].toIntOrNull() ?: 0
            continue
        }
        val trimmed = line.trim()
        if (trimmed.startsWith("Skipped missing paths:")) {
            val rest = trimmed.removePrefix("Skipped missing paths:").trim()
            if (rest.isNotEmpty()) {
                skipped += rest.split(",").count { it.isNotBlank() }
            }
        }
    }
    return skipped
}

/** Visual diff for an `ast_edit` card: the embedded `-N:text`/`+N:text`
 *  engine model lines from the output first (so
 *  [stripEmbeddedDiffLines] can dedupe them verbatim), else structured
 *  neither source carries a diff line. Only numbered embedded lines
 *  count: a `Parse issues:` section's `- <error>` lines (and any other
 *  unnumbered `-/+` line) are diagnostics, never Removed/Added rows. */
internal fun astEditDiffLines(detailsJson: String, outputText: String): List<DiffLine>? {
    val fromOutput = ArrayList<DiffLine>()
    var inParseIssues = false
    for (line in splitVerbatimLines(outputText)) {
        if (line.trim().startsWith("Parse issues:", ignoreCase = true)) {
            inParseIssues = true
            continue
        }
        if (inParseIssues) continue
        if (line.firstOrNull() != '+' && line.firstOrNull() != '-') continue
        val parsed = embeddedDiffLine(line) ?: continue
        if (parsed.second == null) continue
        fromOutput += DiffLine(text = parsed.third, kind = parsed.first, number = parsed.second)
    }
    if (fromOutput.isNotEmpty()) return fromOutput
    if (detailsJson.isBlank()) return null
    val root = ToolJsonParser(detailsJson).parse() as? JsonValue.Obj ?: return null
    val changes = (root.entries["changes"] as? JsonValue.Arr)?.items ?: return null
    val lines = ArrayList<DiffLine>()
    for (entry in changes) {
        val obj = entry as? JsonValue.Obj ?: continue
        val startLine = ((obj.entries["startLine"] as? JsonValue.Scalar)?.value
            ?: (obj.entries["startLine"] as? JsonValue.Str)?.value)?.toIntOrNull()
        val before = (obj.entries["before"] as? JsonValue.Str)?.value ?: continue
        val after = (obj.entries["after"] as? JsonValue.Str)?.value ?: continue
        splitVerbatimLines(before).forEachIndexed { index, text ->
            lines += DiffLine(text = text, kind = DiffKind.Removed, number = startLine?.plus(index)?.toString())
        }
        splitVerbatimLines(after).forEachIndexed { index, text ->
            lines += DiffLine(text = text, kind = DiffKind.Added, number = startLine?.plus(index)?.toString())
        }
    }
    return lines.takeIf { it.isNotEmpty() }
}

/** Settled cancelled-ask signal for the card header (red row): an ask
 *  that finished as a benign skip — cancelled/canceled/aborted/
 *  interrupted error code, or a blank code with interruption text
 *  (see [ToolRun.isBenignSkip], which itself requires an error row).
 *  Equivalent to the former inline header predicate in ChatToolCards;
 *  the looser body-side check in [askBodyText] is deliberately
 *  separate (see there). */
internal fun ToolRun.isCancelledAsk(benignSkip: Boolean = isBenignSkip()): Boolean =
    name.equals("ask", ignoreCase = true) && !running && benignSkip

/** Ask expanded body: every question with its options (label +
 *  description), then the engine answer text (`User answers:…`) when
 *  present. Null when no question survives parsing (caller falls back
 *  to the raw output). */
internal fun askBodyText(args: Map<String, JsonValue>?, tool: ToolRun): String? {
    val questions = (args?.get("questions") as? JsonValue.Arr)?.items.orEmpty()
    val lines = ArrayList<String>()
    for (item in questions) {
        val obj = item as? JsonValue.Obj ?: continue
        val question = (obj.entries["question"] as? JsonValue.Str)?.value?.trim()
            ?.takeIf { it.isNotEmpty() } ?: continue
        if (lines.isNotEmpty()) lines += ""
        lines += question
        val options = (obj.entries["options"] as? JsonValue.Arr)?.items.orEmpty()
        for (option in options) {
            when (option) {
                is JsonValue.Str -> if (option.value.isNotBlank()) lines += "- ${option.value.trim()}"
                is JsonValue.Obj -> {
                    val label = (option.entries["label"] as? JsonValue.Str)?.value?.trim()
                        ?.takeIf { it.isNotEmpty() } ?: continue
                    val description = (option.entries["description"] as? JsonValue.Str)?.value?.trim()
                        ?.takeIf { it.isNotEmpty() }
                    lines += if (description != null) "- $label: $description" else "- $label"
                }
                else -> Unit
            }
        }
    }
    if (lines.isEmpty()) {
        val single = verbatimStringArg(args, "question")
            ?: partialStringField(tool.args, "question")
            ?: partialStringField(tool.argsPreview, "question")
        single?.trim()?.takeIf { it.isNotEmpty() }?.let { lines += it }
    }
    // Cancelled ask (user QA): the header row turns red; the body
    // never shows the `cancelled: operation cancelled` error text.
    // Deliberately looser than [ToolRun.isCancelledAsk] (header): the
    // body suppresses the answer text on the error code alone, or on
    // an error output mentioning "cancelled", without requiring a
    // settled error row — unifying either way would paint successful
    // asks red or leak the raw cancelled text here. The code set
    // matches the header's cancel codes so an `aborted` ask cannot
    // paint red while still printing its raw output below.
    val cancelled = tool.errorCode.equals("cancelled", true) ||
        tool.errorCode.equals("canceled", true) ||
        tool.errorCode.equals("aborted", true) ||
        tool.errorCode.equals("interrupted", true) ||
        (tool.isError && tool.output.contains("cancelled", ignoreCase = true)) ||
        // Blank-code interruption prose ("operation aborted" etc.):
        // the header already paints these red via isBenignSkip, so
        // the body must suppress the same rows or the raw error text
        // leaks in as fake answers (RevCardsFooterA finding 6).
        tool.isBenignSkip()
    // Empty string (not null) for cancelled rows with no parsable
    // question: null would fall back to raw outputText at the call
    // site and leak the cancelled prose into the body.
    if (lines.isEmpty()) return if (cancelled) "" else null
    val answers = if (cancelled) "" else tool.output.trim()
    return if (answers.isEmpty()) {
        lines.joinToString("\n")
    } else {
        (lines + listOf("", answers)).joinToString("\n")
    }
}

/** Current todo item for the header segment: the first in-progress task
 *  in `details.phases`, else the args `task`/`item` target. */
private fun todoCurrentItem(tool: ToolRun, args: Map<String, JsonValue>?): String? {
    if (tool.detailsJson.isNotBlank()) {
        val root = ToolJsonParser(tool.detailsJson).parse() as? JsonValue.Obj
        val phases = (root?.entries?.get("phases") as? JsonValue.Arr)?.items.orEmpty()
        for (phaseValue in phases) {
            val phase = phaseValue as? JsonValue.Obj ?: continue
            val tasks = (phase.entries["tasks"] as? JsonValue.Arr)?.items.orEmpty()
            for (taskValue in tasks) {
                val task = taskValue as? JsonValue.Obj ?: continue
                if ((task.entries["status"] as? JsonValue.Str)?.value == "in_progress") {
                    (task.entries["content"] as? JsonValue.Str)?.value?.trim()
                        ?.takeIf { it.isNotEmpty() }?.let { return it }
                }
            }
        }
    }
    return verbatimStringArg(args, "task", "item")?.trim()?.takeIf { it.isNotEmpty() }
        ?: partialStringField(tool.args, "task", "item")
}

/** Drop trailing incomplete-hunk lines (removals / `@@` headers) from a
 *  still-streaming diff; never blanks the whole diff. */
internal fun stabilizeStreamingDiffLines(lines: List<DiffLine>): List<DiffLine> {
    var end = lines.size
    while (end > 1) {
        val line = lines[end - 1]
        if (line.kind != DiffKind.Removed && !line.text.startsWith("@@")) break
        end--
    }
    return if (end == lines.size) lines else lines.subList(0, end)
}

private fun buildEditDiffLines(
    tool: ToolRun,
    args: Map<String, JsonValue>?,
): List<DiffLine> {
    val lines = ArrayList<DiffLine>()
    splitVerbatimLines(tool.editContextBefore).forEach { line ->
        lines += DiffLine(line, DiffKind.Context)
    }
    verbatimStringArg(args, "oldText", "old_string", "old_text", "old", "oldStr")?.let { old ->
        splitVerbatimLines(old).forEach { line ->
            lines += DiffLine(line, DiffKind.Removed)
        }
    }
    verbatimStringArg(args, "newText", "new_string", "new_text", "new", "newStr")?.let { new ->
        splitVerbatimLines(new).forEach { line ->
            lines += DiffLine(line, DiffKind.Added)
        }
    }
    splitVerbatimLines(tool.editContextAfter).forEach { line ->
        lines += DiffLine(line, DiffKind.Context)
    }
    return lines
}

private fun editPath(
    args: Map<String, JsonValue>?,
    rawArgs: String,
): String? {
    if (args != null) {
        for (key in listOf("path", "file_path", "file", "filename")) {
            val value = (args[key] as? JsonValue.Str)?.value?.trim()
            if (!value.isNullOrEmpty()) return value
        }
        verbatimStringArg(args, "input", "patch", "diff")?.let { decoded ->
            pathFromPatch(decoded)?.let { return it }
        }
    }
    return pathFromPatch(rawArgs.trim().removePrefix("\""))
}

/** First non-blank string field of a details object (`path` etc.). */
private fun detailsStringField(detailsJson: String, vararg keys: String): String? {
    if (detailsJson.isBlank()) return null
    val root = ToolJsonParser(detailsJson).parse() as? JsonValue.Obj ?: return null
    for (key in keys) {
        val value = (root.entries[key] as? JsonValue.Str)?.value?.trim()
        if (!value.isNullOrEmpty()) return value
    }
    return null
}

/** Engine `details.diff`: numbered lines `-12|old` / `+13|new` / ` 12|ctx`
 *  (contract S1+S2). Null when absent/blank/unparseable. */
internal fun detailsDiffLines(detailsJson: String): List<DiffLine>? {
    if (detailsJson.isBlank()) return null
    val root = ToolJsonParser(detailsJson).parse() as? JsonValue.Obj ?: return null
    val diff = (root.entries["diff"] as? JsonValue.Str)?.value ?: return null
    if (diff.isBlank()) return null
    val allLines = splitVerbatimLines(diff)
    // Unified-diff file headers (`--- a/x`, `+++ b/x`) are stripped only
    // where a hunk follows: at the start, or right before an `@@` line
    // (multi-file patches repeat the pair per file). A content line that
    // merely starts with `--- `/`+++ ` mid-hunk is real removed/added text
    // and survives, since the next line is content, not `@@`.
    fun isFileHeader(line: String): Boolean {
        val trimmed = line.trimEnd()
        return trimmed == "---" || trimmed == "+++" || trimmed.startsWith("--- ") || trimmed.startsWith("+++ ")
    }
    val rawLines = allLines.filterIndexed { index, line ->
        if (!isFileHeader(line)) {
            true
        } else {
            val nextIsHunk = allLines.getOrNull(index + 1)?.startsWith("@@") == true
            val pairThenHunk = isFileHeader(allLines.getOrNull(index + 1).orEmpty()) &&
                allLines.getOrNull(index + 2)?.startsWith("@@") == true
            !(nextIsHunk || pairThenHunk)
        }
    }
    if (rawLines.isEmpty()) return null
    return rawLines.map { line ->
        val kind = when (line.firstOrNull()) {
            '+' -> DiffKind.Added
            '-' -> DiffKind.Removed
            else -> DiffKind.Context
        }
        val pipe = if (line.isNotEmpty() && (line[0] == '+' || line[0] == '-' || line[0] == ' ')) line.indexOf('|', 1) else -1
        val number = if (pipe > 1) line.substring(1, pipe).trim().takeIf { it.isNotEmpty() && it.all(Char::isDigit) } else null
        if (number != null) {
            DiffLine(text = line.substring(pipe + 1), kind = kind, number = number)
        } else if (line.isNotEmpty() && (line[0] == '+' || line[0] == '-' || line[0] == ' ')) {
            DiffLine(text = line.substring(1), kind = kind)
        } else {
            DiffLine(text = line, kind = DiffKind.Context)
        }
    }
}

/** Variant A collapsed input line: semantic per tool, never raw JSON.
 *  read/glob/grep/ast_grep/write/edit(+apply_patch/ast_edit) → path or
 *  pattern; bash → whitespace-collapsed command; web_search → query;
 *  ask → first question; todo → "" (verb + facts only, see below). */
private fun collapsedInputLine(
    toolName: String,
    args: Map<String, JsonValue>?,
    tool: ToolRun,
    detailsPath: String?,
): String {
    val pathKeys = arrayOf("path", "file_path", "file", "filename")
    val raw: String? = when (toolName) {
        // Todo header is verb + facts (op/progress) only: the first task
        // already leads the expanded body, so repeating it here would
        // dedupe-fail and middle-truncate into a leading-ellipsis segment.
        "todo" -> ""
        "think" -> (verbatimStringArg(args, "thoughts", "thought")
            ?: partialStringField(tool.args, "thoughts", "thought")
            ?: partialStringField(tool.argsPreview, "thoughts", "thought"))
            ?.lineSequence()?.firstOrNull()?.trim()
        "bash", "shell" -> (verbatimStringArg(args, "command")
            ?: partialStringField(tool.args, "command")
            ?: partialStringField(tool.argsPreview, "command"))
            ?.replace(WHITESPACE_RUN_REGEX, " ")?.trim()
        "web_search" -> verbatimStringArg(args, "query")
            ?: partialStringField(tool.args, "query")
            ?: partialStringField(tool.argsPreview, "query")
        "eval" -> verbatimStringArg(args, "language")?.trim()?.takeIf { it.isNotEmpty() }
            ?: partialStringField(tool.args, "language")?.trim()?.takeIf { it.isNotEmpty() }
            ?: partialStringField(tool.argsPreview, "language")?.trim()?.takeIf { it.isNotEmpty() }
        "ask" -> toolTargetSummary(toolName, args)
            ?: partialStringField(tool.args, "question")
            ?: partialStringField(tool.argsPreview, "question")
        "edit", "apply_patch", "ast_edit" -> detailsPath
            ?: editPath(args, tool.args)
            ?: partialStringField(tool.argsPreview, *pathKeys, "pat", "pattern", "query")
            ?: partialStringField(tool.args, *pathKeys, "pat", "pattern", "query")
            ?: toolTargetSummary(toolName, args)
        "read", "write", "glob", "grep", "ast_grep" -> toolTargetSummary(toolName, args)
            ?: partialStringField(tool.argsPreview, *pathKeys, "pattern", "pat", "query")
            ?: partialStringField(tool.args, *pathKeys, "pattern", "pat", "query")
        else -> toolTargetSummary(toolName, args)
            ?: args?.entries?.firstOrNull()?.let { "${it.key}: ${inlineValue(it.value)}" }
            ?: partialStringField(tool.args, "path", "pattern", "query", "pat")
    }
    return raw?.replace('\n', ' ')?.trim().orEmpty()
}

/** Stable same-target key for a finished todo call: `op` (+`phase`) and
 *  the targeted task/item texts from its args (singular `task`/`item`,
 *  `items`/`list`/`tasks` entries, string or content-bearing objects).
 *  Todo's collapsed header input is blank by design, so digest failure
 *  matching cannot reuse it; texts are whitespace-collapsed and bounded
 *  so retries of the same operation match while different tasks do not.
 *  Falls back to the bounded raw args when nothing structured parses. */
internal fun todoFailureTarget(tool: ToolRun): String {
    val args = parseToolArgs(tool.args)
    fun bounded(raw: String?): String? =
        raw?.replace(WHITESPACE_RUN_REGEX, " ")?.trim()?.take(120)?.takeIf { it.isNotEmpty() }
    val op = bounded(
        verbatimStringArg(args, "op")
            ?: partialStringField(tool.args, "op")
            ?: partialStringField(tool.argsPreview, "op"),
    )
    val phase = bounded(verbatimStringArg(args, "phase"))
    val texts = ArrayList<String>()
    fun collect(value: JsonValue?) {
        when (value) {
            is JsonValue.Str -> bounded(value.value)?.let { texts += it }
            is JsonValue.Arr -> value.items.forEach { collect(it) }
            is JsonValue.Obj -> {
                val direct = listOf("content", "item")
                    .firstNotNullOfOrNull { key -> (value.entries[key] as? JsonValue.Str)?.value }
                if (direct != null) {
                    bounded(direct)?.let { texts += it }
                } else {
                    collect(value.entries["items"])
                    collect(value.entries["list"])
                    collect(value.entries["tasks"])
                }
            }
            else -> Unit
        }
    }
    bounded(verbatimStringArg(args, "task") ?: partialStringField(tool.args, "task"))
        ?.let { texts += it }
    bounded(verbatimStringArg(args, "item"))?.let { texts += it }
    collect(args?.get("items"))
    collect(args?.get("list"))
    collect(args?.get("tasks"))
    val parts = listOfNotNull(op?.let { "op:$it" }, phase?.let { "phase:$it" }) + texts
    val target = parts.joinToString("|").take(240)
    return target.ifEmpty { tool.args.trim().take(200) }
}


private data class TodoTaskView(val content: String, val status: String, val blocker: String?)
private data class TodoPhaseView(val name: String, val tasks: List<TodoTaskView>)

/** Header of the raw-engine `Remaining items (7):` summary section. */
private val WHITESPACE_RUN_REGEX = Regex("\\s+")
private val GREP_SKIPPED_COUNT_REGEX = Regex("""[\[(](\d+) file\(s\) skipped""")
private val TODO_TRAILING_STATUS_REGEX =
    Regex("""\s*\[(completed|in_progress|pending|blocked)\]\s*(\([^)]*\))?\s*$""")
private val TODO_TRAILING_PAREN_REGEX =
    Regex("""\s*\((in progress|blocked[^)]*|dropped)\)\s*$""")
private val ROMAN_ITEM_PREFIX_REGEX = Regex("""^[IVXLCDM]+\.\s""")
private val GREP_INLINE_SKIPPED_REGEX = Regex("""\s*\(\d+ file\(s\) skipped: unreadable\)""")
private val TODO_REMAINING_ITEMS_HEADER_REGEX = Regex("""^\s*Remaining items(\s*\(\d+\))?\s*:.*$""")

/** [text] without the `Remaining items …:` section that precedes the
 *  phase list in raw engine todo output: its item rows duplicate the
 *  phase rows below, so counting/rendering both sets double-counts
 *  every remaining task. The section runs from its header until the
 *  first blank or non-item line (a progress/phase header). Used when
 *  `details.phases` is absent (see [todoCountsOf]). */
internal fun withoutTodoRemainingItemsSection(text: String): String {
    if (text.isEmpty()) return text
    val kept = ArrayList<String>()
    var inRemaining = false
    var droppedAny = false
    for (line in splitVerbatimLines(text)) {
        if (TODO_REMAINING_ITEMS_HEADER_REGEX.matches(line)) {
            inRemaining = true
            droppedAny = true
            continue
        }
        if (inRemaining) {
            val trimmed = line.trim()
            val isItemRow = trimmed.isNotEmpty() && (
                todoLineState(line, emptySet()) != TodoLineState.Normal ||
                    trimmed.startsWith("- ") || trimmed.startsWith("-\t") ||
                    trimmed.startsWith("├─") || trimmed.startsWith("└─")
                )
            if (isItemRow) {
                droppedAny = true
                continue
            }
            inRemaining = false
        }
        kept += line
    }
    return if (droppedAny) kept.joinToString("\n") else text
}

/** Whole-line patterns of todo rows that only repeat progress
 *  counters (`Overall: 1/8 done…`, `Active phase 1/2 … (1/8)`,
 *  `Remaining items (7):`, a bare `Todo 1/8` / `1/8` line). The
 *  pinned todo bar already shows progress, so the expanded body
 *  hides these rows; item rows (prefixed task lines) never match. */
private val TODO_PROGRESS_ONLY_LINE_REGEXES = listOf(
    Regex("""^\s*Overall:\s*\d+/\d+\b.*$"""),
    Regex("""^\s*Active phase\s+\d+/\d+\b.*$"""),
    TODO_REMAINING_ITEMS_HEADER_REGEX,
    Regex("""^\s*(Todo\s+)?\d+/\d+(\s+(done|completed))?\.?\s*$""", RegexOption.IGNORE_CASE),
)

/** [text] without progress-only todo rows (see
 *  [TODO_PROGRESS_ONLY_LINE_REGEXES]) and without the duplicate
 *  `Remaining items` section rows (see
 *  [withoutTodoRemainingItemsSection]); unchanged when none match. */
internal fun withoutTodoProgressOnlyLines(text: String): String {
    if (text.isEmpty()) return text
    val source = withoutTodoRemainingItemsSection(text)
    val kept = ArrayList<String>()
    var droppedAny = source != text
    for (line in splitVerbatimLines(source)) {
        if (TODO_PROGRESS_ONLY_LINE_REGEXES.any { it.matches(line) }) {
            droppedAny = true
        } else {
            kept += line
        }
    }
    return if (droppedAny) kept.joinToString("\n") else text
}

/** State of one todo expanded-body line (see [todoLineState]). */
internal enum class TodoLineState { DoneBefore, DoneJustNow, InProgress, Pending, Normal }

/** Normalized todo title used for before/just-now comparison. */
internal fun normalizeTodoTitle(raw: String): String =
    raw.replace(WHITESPACE_RUN_REGEX, " ").trim().lowercase()

/** Extractable task title from a todo body [line]: tree branch, status
 *  glyph, checkbox, bracket status, phase/blocker/dropped suffixes are
 *  stripped; "" for non-item lines. */
internal fun todoLineTitle(line: String): String {
    var text = line.trim()
    if (text.startsWith("├─") || text.startsWith("└─")) {
        text = text.drop(2).trim()
        val glyph = text.firstOrNull()
        if (glyph != null && glyph in "✓●!—○") text = text.drop(1).trim()
    }
    val checkboxMatch = TODO_CHECKBOX_REGEX.find(text)
    if (checkboxMatch != null) {
        text = text.substring(checkboxMatch.range.last + 1).trim()
    } else if (text.startsWith("- ")) {
        text = text.drop(2).trim()
    }
    text = text.replace(TODO_TRAILING_STATUS_REGEX, "")
    text = text.replace(TODO_TRAILING_PAREN_REGEX, "")
    text = text.substringBefore(" — ").trim()
    return text
}

/** Whether [line] is a todo error line (`error: ...`, from details). */
internal fun isTodoErrorLine(line: String): Boolean =
    line.trim().startsWith("error:", ignoreCase = true)

private fun todoCompletedGlyph(line: String): Boolean {
    val trimmed = line.trim()
    if (trimmed.startsWith("├─") || trimmed.startsWith("└─")) {
        val glyph = trimmed.drop(2).trim().firstOrNull() ?: return false
        return glyph == '✓' || glyph == '—'
    }
    return false
}

/** Classify a todo expanded-body [line] against [beforeDoneTitles]
 *  (normalized titles already done before this call; see
 *  [ToolPresentation.todoBeforeDoneTitles]): completed-before renders
 *  dimmed, completed-just-now renders success+strikethrough, in-progress
 *  (●/! glyphs, `[in_progress]`/`[blocked]`, `(in progress)` tags) renders
 *  normal, pending (○, unchecked, `[pending]`) renders dimmed, and
 *  everything else (phase headers, error lines) is [TodoLineState.Normal]
 *  — callers keep error-color precedence for error lines. Covers
 *  structured lines (`├─ ✓ done`, `└─ ○ open`) and raw engine lines
 *  (`- [X] done`, `- [ ] open (in progress)`, `(dropped)` counts done). */
internal fun todoLineState(line: String, beforeDoneTitles: Set<String>): TodoLineState {
    if (isTodoErrorLine(line)) return TodoLineState.Normal
    val trimmed = line.trim()
    val dropped = trimmed.contains("(dropped)")
    val completed = todoCompletedGlyph(trimmed) || dropped ||
        trimmed.contains("[completed]") ||
        (TODO_CHECKBOX_REGEX.find(trimmed)?.groupValues?.get(1)?.equals("x", ignoreCase = true) == true)
    if (completed) {
        val title = normalizeTodoTitle(todoLineTitle(trimmed))
        return if (title.isNotEmpty() && title in beforeDoneTitles) {
            TodoLineState.DoneBefore
        } else {
            TodoLineState.DoneJustNow
        }
    }
    if (trimmed.startsWith("├─") || trimmed.startsWith("└─")) {
        val glyph = trimmed.drop(2).trim().firstOrNull()
        return when (glyph) {
            '●', '!' -> TodoLineState.InProgress
            '○' -> TodoLineState.Pending
            else -> TodoLineState.Normal
        }
    }
    if (trimmed.contains("[in_progress]") || trimmed.contains("[blocked]") ||
        trimmed.contains("(in progress)") || TODO_BLOCKED_REGEX.containsMatchIn(trimmed)
    ) {
        return TodoLineState.InProgress
    }
    if (TODO_CHECKBOX_REGEX.find(trimmed) != null || trimmed.contains("[pending]")) {
        return TodoLineState.Pending
    }
    return TodoLineState.Normal
}

/** `(blocked:` / `(blocked)` marker, shared by [todoLineState] and
 *  [todoIconStatus] so both classify blocked rows identically. */
private val TODO_BLOCKED_REGEX = Regex("""\(blocked[:)]""")


private val TODO_CHECKBOX_REGEX = Regex("""-\s*\[([ Xx])\]""")

/** Strip per-line leading whitespace from a todo body so item lines align
 *  with the left edge of other tools' bodies (raw engine lines carry
 *  2–4 leading spaces; structured lines carry none). */
internal fun dedentTodoLines(text: String): String {
    if (text.isEmpty()) return text
    val lines = splitVerbatimLines(text)
    return if (lines.any { it.startsWith(" ") || it.startsWith("\t") }) {
        lines.joinToString("\n") { it.trimStart() }
    } else {
        text
    }
}

/** Todo body counter line: active (in-progress/blocked), upcoming
 *  (pending) and done (completed/abandoned) task counts. */
internal data class TodoCounts(val active: Int, val upcoming: Int, val done: Int)

/** [TodoCounts] for the todo body counter line: `details.phases`
 *  statuses when countable, else body-line states via [todoLineState]
 *  over ONE source only — the `Remaining items` summary section rows
 *  are ignored (they duplicate the phase rows below).
 *  Null when nothing is countable. */
internal fun todoCountsOf(
    detailsJson: String,
    bodyText: String,
    beforeDoneTitles: Set<String>,
): TodoCounts? {
    if (detailsJson.isNotBlank()) {
        val root = ToolJsonParser(detailsJson).parse() as? JsonValue.Obj
        val phases = (root?.entries?.get("phases") as? JsonValue.Arr)?.items
        if (phases != null) {
            var active = 0
            var upcoming = 0
            var done = 0
            for (phaseValue in phases) {
                val phase = phaseValue as? JsonValue.Obj ?: continue
                val tasks = (phase.entries["tasks"] as? JsonValue.Arr)?.items.orEmpty()
                for (taskValue in tasks) {
                    val task = taskValue as? JsonValue.Obj ?: continue
                    (task.entries["content"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() } ?: continue
                    when ((task.entries["status"] as? JsonValue.Str)?.value) {
                        "completed", "abandoned" -> done++
                        "in_progress", "blocked" -> active++
                        else -> upcoming++
                    }
                }
            }
            if (active + upcoming + done > 0) return TodoCounts(active, upcoming, done)
        }
    }
    var active = 0
    var upcoming = 0
    var done = 0
    for (line in splitVerbatimLines(withoutTodoRemainingItemsSection(bodyText))) {
        when (todoLineState(line, beforeDoneTitles)) {
            TodoLineState.InProgress -> active++
            TodoLineState.Pending -> upcoming++
            TodoLineState.DoneBefore, TodoLineState.DoneJustNow -> done++
            TodoLineState.Normal -> Unit
        }
    }
    return if (active + upcoming + done > 0) TodoCounts(active, upcoming, done) else null
}

/** Todo body line with tree glyphs (`├─`/`└─`), a leading checkbox
 *  (`[ ]`/`[x]`) and a leading state glyph removed: the body renders
 *  [TodoStatusIcon] per row, so raw markers would duplicate it.
 *  Roman phase numbers and the remaining text stay verbatim. */
internal fun todoDisplayLine(line: String): String {
    var text = line.trim()
    val hadTreePrefix = text.startsWith("├─") || text.startsWith("└─")
    if (hadTreePrefix) text = text.drop(2).trim()
    // Markdown fallback lines carry a "- "/"* " bullet before the
    // checkbox ("- [X] …") — drop it or the raw marker duplicates
    // the status icon.
    if (text.startsWith("- ") || text.startsWith("* ")) text = text.drop(2).trimStart()
    text = when {
        text.startsWith("[ ]") -> text.drop(3)
        text.startsWith("[x]") || text.startsWith("[X]") -> text.drop(3)
        else -> text
    }.trimStart()
    val glyphs = if (hadTreePrefix) "●○■□☑☒✓✔!—" else "●○■□☑☒✓✔—"
    val first = text.firstOrNull()
    return if (first != null && first in glyphs) text.drop(1).trimStart() else text
}

/** Icon status for a todo body row, or null for phase-header rows
 *  (rendered as plain text without a checkbox). Blocked/abandoned
 *  tree glyphs (`!`/`—`) outrank the generic in-progress mapping —
 *  [todoLineState] classifies `!` as InProgress, which would
 *  otherwise render a neutral checked box for a blocked task. */
internal fun todoIconStatus(line: String, state: TodoLineState): String? {
    if (isTodoErrorLine(line)) return "blocked"
    val trimmed = line.trim()
    val body = if (trimmed.startsWith("├─") || trimmed.startsWith("└─")) {
        trimmed.drop(2).trim()
    } else {
        trimmed
    }
    return when {
        body.firstOrNull() == '—' -> "abandoned"
        state == TodoLineState.DoneBefore || state == TodoLineState.DoneJustNow -> "completed"
        body.firstOrNull() == '!' -> "blocked"
        body.contains("[blocked]") || TODO_BLOCKED_REGEX.containsMatchIn(body) -> "blocked"
        state == TodoLineState.InProgress -> "in_progress"
        state == TodoLineState.Pending -> "pending"
        else -> null
    }
}

/** Indent depth of a todo body line: task rows (tree-prefixed or
 *  state-bearing) sit one level under their phase header; phase/error
 *  lines sit at the left edge. */
internal fun todoLineDepth(line: String, beforeDoneTitles: Set<String> = emptySet()): Int {
    val trimmed = line.trim()
    if (trimmed.startsWith("├─") || trimmed.startsWith("└─")) return 1
    if (ROMAN_ITEM_PREFIX_REGEX.containsMatchIn(trimmed)) return 0
    if (isTodoErrorLine(trimmed)) return 0
    return when (todoLineState(line, beforeDoneTitles)) {
        TodoLineState.Normal -> 0
        else -> 1
    }
}

/** Titles completed by THIS todo call: engine `details.completedTasks`
 *  contents, plus the `task`/`item` target of a `done` op — but only
 *  when neither `completedTasks` nor a `phases` snapshot is present.
 *  A `phases` array is an authoritative post-state snapshot: just-now
 *  derives solely from `completedTasks` transitions (engines omit the
 *  key when the transition list is empty, e.g. re-done of an already
 *  completed task), so the args target must not fall back in. */
private fun todoJustCompletedTitles(tool: ToolRun, args: Map<String, JsonValue>?): Set<String> {
    val titles = HashSet<String>()
    var hasCompletedTasks = false
    var hasPhases = false
    if (tool.detailsJson.isNotBlank()) {
        val root = ToolJsonParser(tool.detailsJson).parse() as? JsonValue.Obj
        hasPhases = root?.entries?.get("phases") is JsonValue.Arr
        val completedTasks = root?.entries?.get("completedTasks") as? JsonValue.Arr
        if (completedTasks != null) {
            hasCompletedTasks = true
            completedTasks.items.forEach { entry ->
                val obj = entry as? JsonValue.Obj ?: return@forEach
                (obj.entries["content"] as? JsonValue.Str)?.value?.let { titles += normalizeTodoTitle(it) }
            }
        }
    }
    val op = verbatimStringArg(args, "op") ?: partialStringField(tool.args, "op")
    if (!hasCompletedTasks && !hasPhases && op.equals("done", ignoreCase = true)) {
        verbatimStringArg(args, "task", "item")?.let { titles += normalizeTodoTitle(it) }
    }
    return titles
}

/** Normalized titles that were already completed before this todo call:
 *  completed titles visible in the post-state body minus the titles
 *  this call completed (see [todoJustCompletedTitles]). */
internal fun computeTodoBeforeDoneTitles(
    tool: ToolRun,
    args: Map<String, JsonValue>?,
    bodyText: String,
): Set<String> {
    val justNow = todoJustCompletedTitles(tool, args)
    val completed = HashSet<String>()
    for (line in splitVerbatimLines(bodyText)) {
        val state = todoLineState(line, emptySet())
        if (state == TodoLineState.DoneJustNow) {
            normalizeTodoTitle(todoLineTitle(line)).takeIf { it.isNotEmpty() }?.let { completed += it }
        }
    }
    return completed - justNow
}

/**
 * Expanded todo: ONLY the target edit zone of this call fully expanded —
 * every phase header (`IX. Name`, counter suffix omitted — the
 * pinned bar shows progress) always shows; under a phase, only
 * changed items show; unaffected leaf items are hidden.
 *
 * Derivation (prior list state is not carried on [ToolRun], so the zone is
 * derived from this call's args + the post-state in `details.phases`):
 * engine `details.completedTasks` (phase+content transitions, todo.rs:789)
 * plus args targets — init: every `list`/`items` entry (all new);
 * append: `items`; start/done/block/unblock/rm/drop: `task` (and its
 * `phase`); plus post-state active items (`in_progress`/`blocked`, which
 * covers engine auto-start normalization after done/block/rm).
 */
private fun todoExpandedText(detailsJson: String, args: Map<String, JsonValue>?, rawArgs: String): String? {
    if (detailsJson.isBlank()) return structuredTodoText(detailsJson)
    val root = ToolJsonParser(detailsJson).parse() as? JsonValue.Obj ?: return structuredTodoText(detailsJson)
    val phaseValues = (root.entries["phases"] as? JsonValue.Arr)?.items ?: return structuredTodoText(detailsJson)
    val phases = phaseValues.mapNotNull { phaseValue ->
        val phase = phaseValue as? JsonValue.Obj ?: return@mapNotNull null
        val name = (phase.entries["name"] as? JsonValue.Str)?.value.orEmpty()
        val tasks = ((phase.entries["tasks"] as? JsonValue.Arr)?.items.orEmpty()).mapNotNull { taskValue ->
            val task = taskValue as? JsonValue.Obj ?: return@mapNotNull null
            val content = (task.entries["content"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            TodoTaskView(
                content = content,
                status = (task.entries["status"] as? JsonValue.Str)?.value ?: "pending",
                blocker = (task.entries["blocker"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() },
            )
        }
        TodoPhaseView(name, tasks)
    }
    val parsedArgs = args ?: parseToolArgs(rawArgs)
    val changedContents = HashSet<String>()
    val changedPhases = HashSet<String>()
    (root.entries["completedTasks"] as? JsonValue.Arr)?.items?.forEach { entry ->
        val obj = entry as? JsonValue.Obj ?: return@forEach
        (obj.entries["content"] as? JsonValue.Str)?.value?.let { changedContents += it }
        (obj.entries["phase"] as? JsonValue.Str)?.value?.let { changedPhases += it }
    }
    val op = (root.entries["op"] as? JsonValue.Str)?.value?.trim()
        ?: parsedArgs?.let { verbatimStringArg(it, "op")?.trim() }
    val argPhase = parsedArgs?.let { verbatimStringArg(it, "phase")?.trim()?.takeIf { p -> p.isNotEmpty() } }
    when (op) {
        "init" -> {
            ((parsedArgs?.get("list") as? JsonValue.Arr)?.items.orEmpty()).forEach { entry ->
                val obj = entry as? JsonValue.Obj ?: return@forEach
                (obj.entries["phase"] as? JsonValue.Str)?.value?.let { changedPhases += it }
                ((obj.entries["items"] as? JsonValue.Arr)?.items.orEmpty()).forEach { item ->
                    (item as? JsonValue.Str)?.value?.let { changedContents += it }
                }
            }
            ((parsedArgs?.get("items") as? JsonValue.Arr)?.items.orEmpty()).forEach { item ->
                (item as? JsonValue.Str)?.value?.let { changedContents += it }
            }
            argPhase?.let { changedPhases += it }
        }
        "append" -> {
            ((parsedArgs?.get("items") as? JsonValue.Arr)?.items.orEmpty()).forEach { item ->
                (item as? JsonValue.Str)?.value?.let { changedContents += it }
            }
            argPhase?.let { changedPhases += it }
        }
        "start", "done", "block", "unblock", "rm", "drop" -> {
            parsedArgs?.let { verbatimStringArg(it, "task") }?.let { changedContents += it }
            argPhase?.let { changedPhases += it }
        }
        else -> Unit
    }
    phases.forEach { phase ->
        phase.tasks.forEach { task ->
            if (task.status == "in_progress" || task.status == "blocked") {
                changedContents += task.content
                changedPhases += phase.name
            }
        }
    }
    val errorText = (root.entries["error"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() }
    val lines = ArrayList<String>()
    if (errorText != null) lines += "error: $errorText"
    phases.forEachIndexed { phaseIndex, phase ->
        if (phase.name.isNotBlank()) {
            lines += "${romanPhaseLabel(phaseIndex + 1)}. ${phase.name}"
        }
        val shown = phase.tasks.filter { it.content in changedContents }
        shown.forEachIndexed { taskIndex, task ->
            val glyph = when (task.status) {
                "completed" -> "✓"
                "in_progress" -> "●"
                "blocked" -> "!"
                "abandoned" -> "—"
                else -> "○"
            }
            val branch = if (taskIndex < shown.lastIndex) "├─" else "└─"
            lines += if (task.blocker != null) "$branch $glyph ${task.content} — ${task.blocker}" else "$branch $glyph ${task.content}"
        }
    }
    return lines.takeIf { it.isNotEmpty() }?.joinToString("\n")
}

/** One-line target shown next to the tool name (path/pattern); null when
 *  the tool has no meaningful target (bash/think/todo render the name
 *  only — model input arguments are not echoed). */
private fun toolTargetSummary(toolName: String, args: Map<String, JsonValue>?): String? {
    if (args == null) return null
    return when (toolName) {
        "read", "write", "edit", "apply_patch" -> verbatimStringArg(args, "path", "file_path", "file", "filename")
        "ast_edit" -> verbatimStringArg(args, "path", "file_path", "file", "filename")
            ?: verbatimStringArg(args, "pat", "pattern", "query")
        "glob" -> verbatimStringArg(args, "pattern")
        "grep" -> {
            val pattern = verbatimStringArg(args, "pattern") ?: return null
            val path = verbatimStringArg(args, "path")?.takeIf { it.isNotBlank() }
            if (path == null) pattern else "$pattern in $path"
        }
        "ast_grep" -> verbatimStringArg(args, "pat", "pattern")
        "web_search" -> verbatimStringArg(args, "query")
        "ask" -> ((args["questions"] as? JsonValue.Arr)?.items?.firstOrNull() as? JsonValue.Obj)
            ?.entries?.get("question")?.let { it as? JsonValue.Str }?.value?.takeIf { it.isNotBlank() }
        else -> null
    }
}

/** Aggregate `done/total` across `details.phases` tasks (same status
 *  vocabulary as [structuredTodoText]); null when nothing countable. */
private fun todoProgressLabel(detailsJson: String): String? {
    if (detailsJson.isBlank()) return null
    val root = ToolJsonParser(detailsJson).parse() as? JsonValue.Obj ?: return null
    val phases = (root.entries["phases"] as? JsonValue.Arr)?.items ?: return null
    var done = 0
    var total = 0
    for (phaseValue in phases) {
        val phase = phaseValue as? JsonValue.Obj ?: continue
        val tasks = (phase.entries["tasks"] as? JsonValue.Arr)?.items.orEmpty()
        for (taskValue in tasks) {
            val task = taskValue as? JsonValue.Obj ?: continue
            (task.entries["content"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() } ?: continue
            total++
            val status = (task.entries["status"] as? JsonValue.Str)?.value
            if (status == "completed" || status == "abandoned") done++
        }
    }
    return if (total > 0) "$done/$total" else null
}

/** Structured todo lines from `details.phases` (phase headers +
 *  status glyphs; progress counters omitted, see
 *  [withoutTodoProgressOnlyLines]), or null when details are
 *  absent/unparseable (caller falls back to the raw output text). */
private fun structuredTodoText(detailsJson: String): String? {
    if (detailsJson.isBlank()) return null
    val root = ToolJsonParser(detailsJson).parse() as? JsonValue.Obj ?: return null
    val phases = (root.entries["phases"] as? JsonValue.Arr)?.items ?: return null
    val errorText = (root.entries["error"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() }
    val lines = ArrayList<String>()
    if (errorText != null) lines += "error: $errorText"
    for ((phaseIndex, phaseValue) in phases.withIndex()) {
        val phase = phaseValue as? JsonValue.Obj ?: continue
        val name = (phase.entries["name"] as? JsonValue.Str)?.value.orEmpty()
        val tasks = (phase.entries["tasks"] as? JsonValue.Arr)?.items.orEmpty()
        val validTasks = tasks.mapNotNull { taskValue ->
            val task = taskValue as? JsonValue.Obj ?: return@mapNotNull null
            val content = (task.entries["content"] as? JsonValue.Str)?.value
                ?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            Triple(task, content, (task.entries["status"] as? JsonValue.Str)?.value ?: "pending")
        }
        if (name.isNotBlank()) {
            lines += "${romanPhaseLabel(phaseIndex + 1)}. $name"
        }
        for ((taskIndex, valid) in validTasks.withIndex()) {
            val (task, content, status) = valid
            val glyph = when (status) {
                "completed" -> "✓"
                "in_progress" -> "●"
                "blocked" -> "!"
                "abandoned" -> "—"
                else -> "○"
            }
            val blocker = (task.entries["blocker"] as? JsonValue.Str)?.value
                ?.takeIf { it.isNotBlank() }
            val branch = if (taskIndex < validTasks.lastIndex) "├─" else "└─"
            lines += if (blocker != null) "$branch $glyph $content — $blocker" else "$branch $glyph $content"
        }
    }
    return lines.takeIf { it.isNotEmpty() }?.joinToString("\n")
}

private data class GrepLineParts(val file: String, val no: String, val marker: String, val text: String)

private val GREP_LINE_REGEX = Regex("""^(.+?)[:\-](\d+)([:\-])\s?(.*)$""")

private fun parseGrepLine(line: String): GrepLineParts? {
    val match = GREP_LINE_REGEX.find(line) ?: return null
    val (file, no, marker, text) = match.destructured
    if (file.isBlank()) return null
    return GrepLineParts(file, no, marker, text)
}

/** One grep match line under its file header. */
internal data class GrepMatch(val lineNo: String, val marker: String, val text: String)

/** Grep matches for one file, in output order. */
internal data class GrepFileGroup(val file: String, val matches: List<GrepMatch>)

/** Grep output parsed into per-file groups plus non-matching trailer
 *  lines. Engine lines are `path:line: content` (context lines use
 *  `path-line- content`); anything else is trailer kept verbatim. */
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
        groups = byFile.entries.map { (file, matches) -> GrepFileGroup(file, matches) },
        trailer = trailer,
    )
}

/** Whether the expanded grep body hides its single per-file header
 *  because the card header already shows the searched path (single-file
 *  grep: header `pattern in src/a.kt`, body lists the matches directly). */
internal fun shouldHideGrepGroupHeader(groupCount: Int, file: String, searchPath: String?): Boolean {
    if (groupCount != 1 || searchPath == null) return false
    return normalizeGrepPath(file) == normalizeGrepPath(searchPath)
}

private fun normalizeGrepPath(path: String): String =
    path.trim().removePrefix("./").trimEnd('/')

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
        text == "[grep output truncated]" ||
        text.contains("grep timeout") ||
        (text.startsWith("No more results (") && text.contains("skip="))
}

/** Visible form of one grep trailer line: null when the line is a pure
 *  host diagnostic, otherwise the line with inline technical parentheticals
 *  stripped (`No matches found (N file(s) skipped: unreadable)`). */
private fun cleanGrepLine(line: String): String? {
    if (isGrepTechnicalNotice(line)) return null
    val trimmed = line.trim()
    if (trimmed.startsWith("No matches found") && trimmed.contains("file(s) skipped: unreadable")) {
        return trimmed.replace(GREP_INLINE_SKIPPED_REGEX, "").trim()
    }
    return line
}

private fun stripGrepTechnicalNotices(text: String): String =
    text.lineSequence().mapNotNull(::cleanGrepLine).joinToString("\n").trimEnd()

/** Grep output grouped by file as a tree (OMP style): file headers with
 *  `├─`/`└─`, matches indented under their file, host trailer lines
 *  (`[...]`, notices) kept verbatim after the groups except the technical
 *  host diagnostics ([isGrepTechnicalNotice]). Presentation only; returns
 *  null when no line parses as a match so callers show filtered raw output. */
private fun grepTreeText(text: String): String? {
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
fun isContextToolName(name: String): Boolean = name.lowercase() in CONTEXT_TOOL_NAMES

val CONTEXT_TOOL_NAMES = setOf("read", "glob", "grep", "ast_grep")


/** `done/total done` while a group is still running; null once every
 *  child finished (or for an empty group). */
internal fun groupProgressLabel(tools: List<ToolRun>): String? {
    if (tools.isEmpty() || tools.none { it.running }) return null
    val done = tools.count { !it.running }
    return "$done/${tools.size} done"
}

/** Expanded payload: the tool's primary input when the body does not
 *  already show it — write `content`, think `thoughts`, eval `code`,
 *  apply_patch `input` only when no diff was synthesized (with a diff
 *  the diff body carries it). Everything else is "" here; scalar
 *  metadata lives in [factsPresentation], never in this slot, so the
 *  payload no longer masquerades as labeled `k: v` args. */
private fun payloadPresentation(
    toolName: String,
    args: Map<String, JsonValue>?,
    hasDiff: Boolean,
): String = when (toolName) {
    "write" -> verbatimStringArg(args, "content") ?: ""
    "think" -> verbatimStringArg(args, "thoughts", "thought") ?: ""
    "eval" -> verbatimStringArg(args, "code") ?: ""
    "apply_patch" -> if (hasDiff) "" else verbatimStringArg(args, "input", "patch", "diff") ?: ""
    else -> ""
}

/** Full untruncated expanded target: [collapsedInput] semantics without
 *  the 52-char collapsed cap (the cap lives in the header UI). Bash is
 *  prefixed `$ ` (copy-text parity); ast_edit prefers its engine
 *  `paths` array — joined `; `, with `(+N more)` beyond the first 2 —
 *  falling back to the collapsed line (path/pattern). */
private fun targetLinePresentation(
    toolName: String,
    args: Map<String, JsonValue>?,
    collapsedInput: String,
): String {
    if (toolName == "ast_edit") {
        val paths = (args?.get("paths") as? JsonValue.Arr)?.items
            ?.mapNotNull { (it as? JsonValue.Str)?.value?.trim()?.takeIf { path -> path.isNotEmpty() } }
            .orEmpty()
        if (paths.isNotEmpty()) {
            val shown = paths.take(2).joinToString("; ")
            return if (paths.size > 2) "$shown (+${paths.size - 2} more)" else shown
        }
    }
    if (args != null && (toolName == "glob" || toolName == "ast_grep")) {
        // Path belongs to the target line (uniform with grep's
        // `pattern in path`), not to the facts row as a `path:` label.
        val main = if (toolName == "glob") {
            verbatimStringArg(args, "pattern")
        } else {
            verbatimStringArg(args, "pat", "pattern")
        }?.takeIf { it.isNotBlank() }
        val path = verbatimStringArg(args, "path")?.takeIf { it.isNotBlank() }
        if (main != null) return if (path == null) main else "$main in $path"
    }
    if (collapsedInput.isBlank()) return ""
    return if (toolName == "bash" || toolName == "shell") "$ $collapsedInput" else collapsedInput
}

/** Header facts segments (bare values joined by single spaces at
 *  render as dim meta tokens in the card header), scalar metadata
 *  only, present-and-non-default only (defaults pinned to the engine
 *  schema: bash timeout 300, eval timeout 30, web_search limit 10,
 *  grep/glob gitignore true, grep case true, read offset /
 *  grep context+skip / ast_grep skip 0). Segment forms:
 *  string/number = bare value, timeout = value+`s`, true-flag = bare
 *  key; grep-family flags use `key:value` forms (`case:insensitive`,
 *  `gitignore:false`, `skip:N`, `context:N`, `limit:N`). Whitelist
 *  per tool; edit-family, write and think carry none (diff stats /
 *  path / payload already declare it). Default/custom tools fall
 *  back to bare generic values (header-declared keys dropped).
 *  Unparseable args are silently empty — never raw JSON. */
private fun factsPresentation(
    toolName: String,
    args: Map<String, JsonValue>?,
    collapsedInput: String,
    detailsJson: String,
): List<String> {
    // Todo header facts: bare op (except the default `init`) plus the
    // aggregate `done/total` progress from details — present even when
    // args are unparseable, since the collapsed input carries nothing.
    if (toolName == "todo") {
        val op = when (val value = args?.get("op")) {
            is JsonValue.Str -> value.value
            is JsonValue.Scalar -> value.value
            else -> null
        }?.trim()?.takeIf { it.isNotEmpty() && !it.equals("init", ignoreCase = true) }
        return listOfNotNull(op, todoProgressLabel(detailsJson))
    }
    if (args.isNullOrEmpty()) return emptyList()
    fun scalarText(key: String): String? = when (val value = args[key]) {
        is JsonValue.Str -> value.value
        is JsonValue.Scalar -> value.value
        else -> null
    }
    // Flag keys render bare / negated (`!gitignore`); every
    // other key renders its bare value — string values that happen to
    // read "true"/"false" (a title, a cwd named `true`) must not be
    // mistaken for toggles. Timeouts gain an `s` suffix. The `hidden`
    // key is suppressed entirely (jargon to users) for every tool.
    val flagKeys = setOf("pty", "async", "reset", "multiline", "case", "gitignore", "multi")
    fun fact(key: String): String? {
        val raw = scalarText(key)?.takeIf { it.isNotBlank() } ?: return null
        val normalized = raw.trim().lowercase()
        return when {
            key == "timeout" -> "${inlineValue(args.getValue(key)).trim()}s"
            key in flagKeys && normalized == "true" -> key
            key in flagKeys && normalized == "false" -> "!$key"
            else -> inlineValue(args.getValue(key))
        }
    }
    fun factIf(key: String, keep: (String) -> Boolean): String? =
        if (scalarText(key)?.trim()?.lowercase()?.let(keep) == true) fact(key) else null
    return when (toolName) {
        // Read header carries only the bracketed file count; offset/
        // limit range digits belong to the body lines (user QA).
        "read" -> emptyList()
        // OMP grep meta forms, dim at render: case:insensitive,
        // gitignore:<bool>, skip:<n> after the `pattern in path` head.
        "grep" -> listOfNotNull(
            factIf("case") { it == "false" }?.let { "case:insensitive" },
            factIf("gitignore") { it == "false" }?.let { "gitignore:false" },
            scalarText("skip")?.trim()?.takeIf { it.isNotEmpty() && it != "0" }?.let { "skip:$it" },
            scalarText("context")?.trim()?.takeIf { it.isNotEmpty() && it != "0" }?.let { "context:$it" },
            factIf("multiline") { it == "true" },
            scalarText("limit")?.trim()?.takeIf { it.isNotEmpty() }?.let { "limit:$it" },
        )
        "glob" -> listOfNotNull(
            scalarText("limit")?.trim()?.takeIf { it.isNotEmpty() }?.let { "limit:$it" },
            factIf("gitignore") { it == "false" }?.let { "gitignore:false" },
        )
        "ast_grep" -> listOfNotNull(
            scalarText("skip")?.trim()?.takeIf { it.isNotEmpty() && it != "0" }?.let { "skip:$it" },
        )
        // cwd moves to the dim `cd <dir> &&` header prefix (commandCwd).
        "bash", "shell" -> listOfNotNull(
            factIf("timeout") { it.trim() != "300" },
            factIf("pty") { it == "true" },
            factIf("async") { it == "true" },
        )
        "eval" -> listOfNotNull(
            factIf("timeout") { it.trim() != "30" },
            factIf("reset") { it == "true" },
        )
        "web_search" -> listOfNotNull(
            fact("recency"),
            // Alias dedupe: effective limit only, prefer limit, never both.
            (if (args.containsKey("limit")) "limit" else "num_search_results")
                .takeIf { args.containsKey(it) }
                ?.takeIf { scalarText(it)?.trim() != "10" }
                ?.let { alias -> inlineValue(args.getValue(alias)) },
        )
        "ask" -> {
            val questions = (args["questions"] as? JsonValue.Arr)?.items.orEmpty()
            val anyMulti = questions.any { item ->
                ((item as? JsonValue.Obj)?.entries?.get("multi") as? JsonValue.Scalar)?.value == "true" ||
                    ((item as? JsonValue.Obj)?.entries?.get("multi") as? JsonValue.Str)?.value == "true"
            }
            listOfNotNull(
                "${questions.size}".takeIf { questions.isNotEmpty() },
                "multi".takeIf { anyMulti },
            )
        }
        "edit", "apply_patch", "ast_edit", "write", "think" -> emptyList()
        else -> {
            val declared = headerDeclaredArgKeys(toolName, args, collapsedInput)
            args.entries
                .filter { it.key !in declared && it.key != "hidden" && it.key !in setOf("name", "title", "task", "intent") }
                .mapNotNull { (_, value) -> inlineValue(value).takeIf { it.isNotBlank() } }
        }
    }
}

/** Arg keys already declared by the header line ([collapsedInput], full
 *  untruncated text), so the expanded block must not repeat them. */
internal fun headerDeclaredArgKeys(
    toolName: String,
    args: Map<String, JsonValue>?,
    collapsedInput: String,
): Set<String> {
    if (args.isNullOrEmpty() || collapsedInput.isBlank()) return emptySet()
    val pathKeys = setOf("path", "file_path", "file", "filename")
    return when (toolName) {
        "todo", "think" -> emptySet()
        "bash", "shell" -> setOf("command", "cmd")
        "web_search" -> setOf("query")
        "eval" -> if ((args["language"] as? JsonValue.Str)?.value?.isNotBlank() == true) {
            setOf("language")
        } else {
            emptySet()
        }
        "ask" -> setOf("questions", "question")
        "edit", "apply_patch", "read", "write" -> pathKeys
        "ast_edit" -> {
            val hasPath = pathKeys.any { key ->
                (args[key] as? JsonValue.Str)?.value?.isNotBlank() == true
            }
            if (hasPath) pathKeys else pathKeys + setOf("pat", "pattern", "query")
        }
        "glob" -> setOf("pattern")
        "grep" -> setOf("pattern", "path")
        "ast_grep" -> setOf("pat", "pattern")
        else -> {
            val target = toolTargetSummary(toolName, args)
            if (target != null) {
                setOf("path", "file_path", "file", "filename", "pattern", "pat", "query", "url", "command")
                    .filter { key ->
                        (args[key] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() }
                            ?.let { target.contains(it) } == true
                    }
                    .toSet()
            } else {
                val firstKey = collapsedInput.substringBefore(": ").trim()
                val value = (args[firstKey] as? JsonValue.Str)?.value
                if (firstKey.isNotEmpty() && value != null && !value.contains('\n') && value.length <= 60 && collapsedInput == "$firstKey: $value") {
                    setOf(firstKey)
                } else {
                    emptySet()
                }
            }
        }
    }
}

/** Write result is an engine sentence (`Successfully wrote N bytes to
 *  {path}`): the path is already in the header, so drop the sentence
 *  line and keep any following lines. Single-line results become "". */
internal fun stripWriteSuccessSentence(text: String): String {
    val lines = text.lineSequence().toList()
    if (lines.isEmpty() || !lines.first().startsWith("Successfully wrote ")) return text
    return lines.drop(1).joinToString("\n")
}

private val READ_SNAPSHOT_HEADER_REGEX = Regex("""^\[([^#\]]+)#([^\]]+)\]\s*$""")

/** Read hashline output leads with a `[path#tag]` snapshot line that
 *  repeats the header path; strip it (and one blank separator) when the
 *  snapshot path matches the header path hint. */
internal fun stripReadSnapshotHeader(text: String, pathHint: String?): String {
    val lines = text.lineSequence().toList()
    val first = lines.firstOrNull()?.trim() ?: return text
    val match = READ_SNAPSHOT_HEADER_REGEX.matchEntire(first) ?: return text
    val snapshotPath = match.groupValues[1].trim()
    if (!pathHint.isNullOrBlank() && snapshotPath != pathHint) return text
    var rest = lines.drop(1)
    if (rest.firstOrNull()?.isBlank() == true) rest = rest.drop(1)
    return rest.joinToString("\n")
}

private fun scalarIntArg(args: Map<String, JsonValue>?, key: String): Int? = when (val value = args?.get(key)) {
    is JsonValue.Scalar -> value.value.trim().toIntOrNull()
    is JsonValue.Str -> value.value.trim().toIntOrNull()
    else -> null
}


/** Read body line `<path>` or `<path>:<start>-<end>`: path from
 *  args/details, else the collapsed input, else the `[path#tag]`
 *  snapshot header. The range suffix appears ONLY when the read
 *  actually carried `offset`/`limit` args (clamped to the lines
 *  present in [strippedText]) — never inferred from numbered body
 *  lines (user QA: a range-less read shows neither digits nor the
 *  colon; range digits live on the body lines themselves). */
internal fun readBodyLineOf(
    args: Map<String, JsonValue>?,
    pathHint: String?,
    collapsedInput: String,
    outputText: String,
    strippedText: String,
): String {
    val snapshotPath = READ_SNAPSHOT_HEADER_REGEX.matchEntire(outputText.lineSequence().firstOrNull()?.trim().orEmpty())
        ?.groupValues?.get(1)?.trim()?.takeIf { it.isNotEmpty() }
    val path = pathHint?.trim()?.takeIf { it.isNotEmpty() }
        ?: collapsedInput.trim().takeIf { it.isNotEmpty() }
        ?: snapshotPath
        ?: return ""
    val offset = scalarIntArg(args, "offset")
    val limit = scalarIntArg(args, "limit")
    val lineCount = splitVerbatimLines(strippedText).size
    // Strict 1-based display, mirroring the engine: a negative offset
    // is a tail read (last |offset| lines, never combined with limit),
    // and offset 0 is invalid — neither is clamped into a fabricated
    // range. An inline `path:N-M` selector needs no suffix here: the
    // path itself already carries it and offset/limit stay absent.
    val range = when {
        offset != null && offset < 0 ->
            if (limit != null || lineCount <= 0) {
                null
            } else {
                val start = (lineCount + offset + 1).coerceAtLeast(1)
                "$start-$lineCount"
            }
        offset == 0 -> null
        offset != null || limit != null -> {
            val start = offset ?: 1
            val count = if (lineCount <= 0) 0 else minOf(limit ?: lineCount, lineCount)
            if (count > 0) "$start-${start + count - 1}" else null
        }
        else -> null
    }
    return if (range != null) "$path:$range" else path
}

private fun inlineValue(value: JsonValue, multiline: Boolean = false): String = when (value) {
    is JsonValue.Str -> if (multiline) value.value else value.value.replace('\n', ' ').take(60)
    is JsonValue.Scalar -> value.value
    is JsonValue.Arr -> value.items.joinToString(prefix = "[", postfix = "]", limit = 4) {
        inlineValue(it)
    }
    is JsonValue.Obj -> value.entries.entries.joinToString(prefix = "{", postfix = "}", limit = 3) {
            (key, inner) -> "$key=${inlineValue(inner)}"
    }
}

private fun parseToolArgs(raw: String): Map<String, JsonValue>? {
    val trimmed = raw.trim()
    if (trimmed.isEmpty() || trimmed[0] != '{') return null
    val parsed = ToolJsonParser(trimmed).parse() as? JsonValue.Obj ?: return null
    return parsed.entries
}

/** Verbatim string accessor: returns the first present string value, including empty strings. */
private fun verbatimStringArg(args: Map<String, JsonValue>?, vararg keys: String): String? {
    if (args == null) return null
    for (key in keys) {
        val value = (args[key] as? JsonValue.Str)?.value
        if (value != null) return value
    }
    return null
}

/** Bound for the streamed-arguments preview shown on a running card
 *  (the VM already tail-caps the accumulated raw preview). */
private const val PARTIAL_ARGS_PREVIEW_MAX_CHARS = 4_000

/** Decoded string value of [key] from a *partial* JSON arguments text:
 *  an unterminated trailing string decodes up to end-of-input (an
 *  unfinished escape is dropped). Preview-only heuristic — complete
 *  args always go through [parseToolArgs]. Principle from OMP TS
 *  `partialJsonOf` / `rawTextInputFromPartialJson`
 *  (~/omp-work/.../modes/components/tool-execution.ts:130-149). */
private fun partialStringField(raw: String, vararg keys: String): String? {
    for (key in keys) {
        val needle = "\"$key\""
        var searchFrom = 0
        while (true) {
            val at = raw.indexOf(needle, searchFrom)
            if (at < 0) break
            var i = at + needle.length
            while (i < raw.length && raw[i].isWhitespace()) i++
            if (i >= raw.length || raw[i] != ':') {
                searchFrom = at + needle.length
                continue
            }
            i++
            while (i < raw.length && raw[i].isWhitespace()) i++
            if (i >= raw.length || raw[i] != '"') {
                searchFrom = at + needle.length
                continue
            }
            i++
            val out = StringBuilder()
            var terminated = false
            while (i < raw.length) {
                val c = raw[i]
                when (c) {
                    '"' -> {
                        terminated = true
                        i++
                        break
                    }
                    '\\' -> {
                        if (i + 1 >= raw.length) {
                            i = raw.length
                            break
                        }
                        when (raw[i + 1]) {
                            '"' -> { out.append('"'); i += 2 }
                            '\\' -> { out.append('\\'); i += 2 }
                            '/' -> { out.append('/'); i += 2 }
                            'b' -> { out.append('\b'); i += 2 }
                            'f' -> { out.append('\u000C'); i += 2 }
                            'n' -> { out.append('\n'); i += 2 }
                            'r' -> { out.append('\r'); i += 2 }
                            't' -> { out.append('\t'); i += 2 }
                            'u' -> {
                                val hex = raw.substring(i + 2, minOf(i + 6, raw.length))
                                val code = hex.toIntOrNull(16)
                                if (code == null || hex.length < 4) {
                                    i = raw.length
                                    break
                                }
                                out.append(code.toChar())
                                i += 6
                            }
                            else -> { out.append(raw[i + 1]); i += 2 }
                        }
                    }
                    else -> { out.append(c); i++ }
                }
            }
            // Both a closed string and the streamed (unterminated) tail
            // are usable previews; an empty decode is not a hit.
            if (out.isNotEmpty() || terminated) return out.toString()
            searchFrom = at + needle.length
        }
    }
    return null
}

/** OMP TS `stripTrailingUnbalancedRemoval` (tool-execution.ts:48-69),
 *  adapted: drop a trailing run of removal/`@@` diff lines that has no
 *  later addition, so a half-streamed diff does not show removals whose
 *  replacement has not arrived yet. */
private fun stripTrailingUnbalancedRemoval(text: String): String {
    val lines = text.split("\n")
    var lastAddIdx = -1
    for (rev in lines.indices.reversed()) {
        if (lines[rev].startsWith("+")) {
            lastAddIdx = rev
            break
        }
    }
    var unbalanced = false
    for (idx in lastAddIdx + 1 until lines.size) {
        val line = lines[idx]
        if (line.startsWith("-") || line.startsWith("@@")) {
            unbalanced = true
            break
        }
    }
    if (!unbalanced) return text
    if (lastAddIdx < 0) return ""
    return lines.subList(0, lastAddIdx + 1).joinToString("\n")
}

/** Growing preview text for a running edit/write whose complete args
 *  have not landed yet (engine `tool.arguments_delta` tail in
 *  [ToolRun.argsPreview]): the decoded `content`/`newText` prefix when
 *  extractable, else the bounded raw tail. Null when authoritative
 *  args exist or the tool is not edit/write. */
private fun partialArgsPreviewText(tool: ToolRun): String? {
    if (!tool.running || tool.args.isNotBlank()) return null
    val toolName = tool.name.lowercase()
    if (toolName != "edit" && toolName != "write") return null
    val raw = tool.argsPreview
    if (raw.isBlank()) return null
    val keys = if (toolName == "write") {
        listOf("content")
    } else {
        listOf("newText", "new_string", "new_text", "new", "newStr")
    }
    val decoded = keys.firstNotNullOfOrNull { partialStringField(raw, it) }
    val full = decoded ?: raw
    val bounded = if (full.length <= PARTIAL_ARGS_PREVIEW_MAX_CHARS) {
        full
    } else {
        val tail = full.takeLast(PARTIAL_ARGS_PREVIEW_MAX_CHARS)
        if (tail.isNotEmpty() && tail[0].code in 0xDC00..0xDFFF) tail.substring(1) else tail
    }
    if (decoded == null) return bounded
    // Only diff-shaped text gets the unbalanced-removal strip.
    val diffShaped = bounded.lineSequence().filter { it.isNotEmpty() }
        .all { it[0] == '+' || it[0] == '-' || it[0] == ' ' || it.startsWith("@@") }
    return if (diffShaped) stripTrailingUnbalancedRemoval(bounded) else bounded
}

internal fun splitVerbatimLines(text: String): List<String> {
    if (text.isEmpty()) return emptyList()
    val lines = text.split('\n')
    return if (lines.size > 1 && lines.last().isEmpty()) lines.dropLast(1) else lines
}

/** Expanded Target row visibility: shown only when the full target
 *  carries information the collapsed header does not already show.
 *  The header segments are the source of truth: glob/ast_grep show
 *  pattern and path as separate segments (count included for glob),
 *  ast_grep likewise, and ast_edit shows its joined paths as the
 *  segment — in all those cases the Target row is suppressed unless
 *  a contributing segment was middle-truncated in the header.
 *  Read/bash/shell never show it (header already carries the target,
 *  full text stays available via the copy menu). */
internal fun shouldShowExpandedTarget(
    presentation: ToolPresentation,
    isShell: Boolean,
    toolName: String = "",
): Boolean {
    val name = toolName.lowercase()
    if (isShell || name == "read" || name == "bash" || name == "shell" || name == "ask" || name == "todo") return false
    val target = presentation.targetLine
    if (target.isBlank()) return false
    val segments = presentation.headerSegments
    val main = target.substringBeforeLast(" in ", target)
    val pathPart = target.substringAfterLast(" in ", "")
    val headerShows = segments.contains(target) ||
        (pathPart.isNotEmpty() && segments.contains(main) && segments.contains(pathPart)) ||
        presentation.collapsedInput == target
    if (headerShows) {
        val contributing = setOf(target, presentation.collapsedInput, main, pathPart)
        val segmentTruncated = segments.any { it in contributing && middleTruncate(it) != it }
        return segmentTruncated
    }
    val headerTruncated = middleTruncate(presentation.collapsedInput) != presentation.collapsedInput
    return target != presentation.collapsedInput || headerTruncated
}

/** Lines visible in a capped section: head-kept by default, tail-kept
 *  (args/command output) when [keepTail]; all lines when already fitting. */
internal fun visibleVerbatimLines(
    allLines: List<String>,
    keepTail: Boolean = false,
    cap: Int = TOOL_INLINE_LINE_CAP,
): List<String> = when {
    allLines.size <= cap -> allLines
    keepTail -> allLines.takeLast(cap)
    else -> allLines.take(cap)
}

/** Context lines kept on each side of a folded diff gap. */
internal const val DIFF_CONTEXT_KEEP = 4

/** Unchanged runs longer than this fold into a gap bar. */
internal const val DIFF_FOLD_THRESHOLD = 8

/** Extra hidden lines revealed per gap-bar tap. */
internal const val DIFF_GAP_EXPAND_STEP = 20

/** One rendered row of a diff: a source line, or a folded unchanged gap
 *  hiding [DiffDisplayRow.Gap.hidden] lines behind a tappable bar. */
internal sealed interface DiffDisplayRow {
    data class Line(val line: DiffLine) : DiffDisplayRow
    data class Gap(val gapIndex: Int, val hidden: Int) : DiffDisplayRow
}

/** Fold unchanged runs longer than [DIFF_FOLD_THRESHOLD]: keep
 *  [DIFF_CONTEXT_KEEP] lines adjacent to a neighboring change (4 head +
 *  4 tail for a mid-diff run; the change-adjacent side only for a
 *  leading/trailing run) and collapse the rest into a
 *  [DiffDisplayRow.Gap]. [gapExpanded] maps gap index to extra hidden
 *  lines already revealed (shown contiguously after the kept head). */
internal fun diffDisplayRows(
    lines: List<DiffLine>,
    gapExpanded: Map<Int, Int> = emptyMap(),
): List<DiffDisplayRow> {
    val rows = ArrayList<DiffDisplayRow>(lines.size)
    var gapIndex = 0
    var i = 0
    while (i < lines.size) {
        if (lines[i].kind != DiffKind.Context) {
            rows += DiffDisplayRow.Line(lines[i])
            i++
            continue
        }
        var j = i + 1
        while (j < lines.size && lines[j].kind == DiffKind.Context) j++
        val runLength = j - i
        if (runLength <= DIFF_FOLD_THRESHOLD) {
            for (k in i until j) rows += DiffDisplayRow.Line(lines[k])
        } else {
            val hasBefore = i > 0
            val hasAfter = j < lines.size
            val prefix = if (hasBefore || !hasAfter) DIFF_CONTEXT_KEEP else 0
            val suffix = if (hasAfter || !hasBefore) DIFF_CONTEXT_KEEP else 0
            val hiddenTotal = runLength - prefix - suffix
            val extra = (gapExpanded[gapIndex] ?: 0).coerceIn(0, hiddenTotal)
            val headEnd = i + prefix + extra
            for (k in i until headEnd) rows += DiffDisplayRow.Line(lines[k])
            val remainingHidden = hiddenTotal - extra
            if (remainingHidden > 0) {
                rows += DiffDisplayRow.Gap(gapIndex = gapIndex, hidden = remainingHidden)
            }
            for (k in j - suffix until j) rows += DiffDisplayRow.Line(lines[k])
            gapIndex++
        }
        i = j
    }
    return rows
}

private fun pathFromPatch(raw: String): String? {
    if (raw.isBlank()) return null
    val first = raw.lineSequence().firstOrNull()?.trim().orEmpty()
    if (first.startsWith("[") && first.contains("]")) {
        val end = first.indexOf(']')
        if (end > 1) {
            val inner = first.substring(1, end)
            val hash = inner.indexOf('#')
            val path = if (hash > 0) inner.substring(0, hash) else inner
            if (path.isNotBlank()) return path
        }
    }
    val prefixes = listOf("*** Update File:", "*** Add File:", "*** Delete File:", "+++ b/", "--- a/")
    for (line in raw.lineSequence().take(20)) {
        val trimmed = line.trim()
        for (prefix in prefixes) {
            if (trimmed.startsWith(prefix)) {
                val path = trimmed.removePrefix(prefix).trim()
                if (path.isNotEmpty() && path != "/dev/null") return path
            }
        }
    }
    return null
}
