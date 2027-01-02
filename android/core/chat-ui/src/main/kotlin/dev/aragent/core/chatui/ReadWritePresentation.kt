package dev.aragent.core.chatui

import androidx.compose.runtime.Immutable
import androidx.compose.ui.unit.Dp

/** True while an `ast_edit` call is only staged: still running, or
 *  finished with engine `details.applied == false` (the staging
 *  result; applying happens later via `xd://resolve`, whose own
 *  card is a `write`). An applied array / `true`, a missing flag on
 *  a finished call, and every other tool are not staged. */
internal fun isAstEditStaged(tool: ToolRun): Boolean =
    isAstEditStaged(tool, parseToolJsonObject(tool.detailsJson))

/** Root-taking overload for [isAstEditStaged] (parse-once in
 *  [buildToolPresentation]). */
internal fun isAstEditStaged(tool: ToolRun, detailsRoot: JsonValue.Obj?): Boolean {
    val normalized = toolIdentity(tool.name).normalizedName
    if (normalized != "ast_edit") return false
    if (tool.running) return true
    val root = detailsRoot ?: return false
    return (root.entries["applied"] as? JsonValue.Scalar)?.value == "false"
}

/** Whether an ast_edit diff-stat chip should render in staged style
 *  (neutral surface-low fill + warning left stripe): only when the
 *  call is still staged and there are diff stats to show. */
internal fun showsStagedDiffChip(isStaged: Boolean, stats: DiffStats): Boolean =
    isStaged && (stats.added > 0 || stats.removed > 0)

/** Whether the multi-edit header repeats diff stats: a single-file
 *  `ast_edit` expanded shows path + `+N/-M` once in its file row, so
 *  the header stats hide while expanded (multi-file keeps the
 *  header total; collapsed single-file keeps its header stats). */
internal fun astEditHeaderStatsVisible(
    isAstEdit: Boolean,
    editFileCount: Int,
    expanded: Boolean,
): Boolean = !(isAstEdit && editFileCount == 1 && expanded)

/**
 * One file of a multi-file edit (ast_edit `details.files[]` /
 * `details.perFileResults[]`, ast_edit output sections, or args
 * `paths`): display path as passed, its diff stats, and its own
 * diff lines when a per-file source carries them (null = no
 * per-file diff known; the card falls back to the overall diff).
 */
@Immutable
internal data class EditFileDisplay(
    val path: String,
    val stats: DiffStats,
    val diffLines: List<DiffLine>? = null,
    /** Per-file engine warnings (`perFileResults[].warnings`); empty = none. */
    val warnings: List<String> = emptyList(),
)

/** Unified warnings channel (owner plan): semantic wire fields stay
 *  numeric/textual in the engine; this is the single visual projection.
 *  [badgeCount] drives slot-3 `⚠ N` (0 = hidden), [lines] the
 *  `.out-warn` footer, [isTruncated] the boolean-limit case. */
@Immutable
internal data class ToolWarnings(
    val badgeCount: Int = 0,
    val lines: List<String> = emptyList(),
    val isTruncated: Boolean = false,
) {
    val isEmpty: Boolean get() = badgeCount <= 0 && lines.isEmpty() && !isTruncated
}

/** Verbatim first logical line of [text] ("" for blank text); a
 *  trailing `\r` is dropped, everything else kept as-is. */
internal fun firstLogicalLine(text: String): String =
    text.lineSequence().firstOrNull()?.trimEnd('\r').orEmpty()

/** One-line preview of the first thinking part: its first non-blank
 *  logical line, end-trimmed. Pure (unit-tested); the thinking card
 *  clips it to one line at render. */
internal fun thinkingPreviewLine(parts: List<String>): String =
    parts.firstOrNull().orEmpty().lineSequence()
        .firstOrNull { it.isNotBlank() }?.trim().orEmpty()

private val READ_RANGE_SUFFIX_REGEX = Regex(""":(?:-?\d+)(?:-\d+)?(?:,\d+(?:-\d+)?)*$""")

/** Bare path of a formatted read target (`path:5-6,10` → `path`, tail
 *  selector `path:-3` → `path`): collapsed headers carry the file
 *  only; ranges live on the expanded body lines. */
internal fun stripReadRangeSuffix(target: String): String =
    target.replace(READ_RANGE_SUFFIX_REGEX, "")

/** Read target line: `path` plus `:start-end,start-end` ranges when
 *  present (comma-joined, no spaces; a single-line range renders
 *  bare `start`). Ranges are clamped to start ≥ 1 and de-duplicated
 *  in order; invalid ranges (end < start) drop. */
internal fun formatReadTarget(path: String, ranges: List<IntRange> = emptyList()): String {
    val cleanPath = path.trim()
    if (cleanPath.isEmpty()) return ""
    val seen = LinkedHashSet<IntRange>()
    for (range in ranges) {
        val start = maxOf(1, range.first)
        val end = maxOf(start, range.last)
        seen += start..end
    }
    if (seen.isEmpty()) return cleanPath
    val suffix = seen.joinToString(",") { range ->
        if (range.first == range.last) "${range.first}" else "${range.first}-${range.last}"
    }
    return "$cleanPath:$suffix"
}

/** One file of a (possibly multi-file) `write` call: display path
 *  plus its full content. A write is a per-file full write, never
 *  an edit; multi-file writes render one container per file. */
@Immutable
internal data class WriteFileDisplay(
    val path: String,
    val content: String,
    /** Backend per-file diff lines (`details` `diff`/`patch` entry)
     *  when present; null renders every content line as Added. */
    val diffLines: List<DiffLine>? = null,
)
/** Number of lines written by a `write` call: content lines when the
 *  payload carries content, else added rows of a backend diff. Used
 *  for the header line count instead of diff statistics. */
internal fun writeLineCountOf(files: List<WriteFileDisplay>): Int =
    files.sumOf { file ->
        if (file.content.isNotEmpty()) {
            splitVerbatimLines(file.content).size
        } else {
            file.diffLines?.count { it.kind == DiffKind.Added } ?: 0
        }
    }

/** Full-view tabs for a multi-file Read: one tab per titled section,
 *  workspace root stripped from the header path, first line parsed from
 *  a `:a-b` path suffix. Untitled sections never become tabs. Pure. */
internal fun fullViewReadTabs(
    text: String,
    workspaceRoot: String,
    defaultWrap: Boolean = true,
): List<FullViewTab> = fullViewReadTabs(splitFullTextSections(text), workspaceRoot, defaultWrap)

/** Sections overload for [fullViewReadTabs] (shares the already-split
 *  `readSections` with the `readFullViewTabIndex` seam). Pure. */
internal fun fullViewReadTabs(
    sections: List<Pair<String?, List<String>>>,
    workspaceRoot: String,
    defaultWrap: Boolean = true,
): List<FullViewTab> = sections.mapNotNull { (path, lines) ->
    val rawPath = path?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
    FullViewTab(
        title = toolReadTargetPath(rawPath).substringAfterLast('/'),
        fullPath = rawPath.withoutWorkspaceRoot(workspaceRoot),
        content = lines.joinToString("\n"),
        startLine = fullViewStartLineOf(rawPath),
        defaultWrap = defaultWrap,
    )
}

/** Full-view tabs for a multi-file Write: one tab per file, each with
 *  its own verbatim content (normalized to lines, never glued). Pure. */
internal fun fullViewWriteTabs(
    files: List<WriteFileDisplay>,
    workspaceRoot: String,
    defaultWrap: Boolean = true,
): List<FullViewTab> = files.map { file ->
    FullViewTab(
        title = file.path.substringAfterLast('/'),
        fullPath = file.path.withoutWorkspaceRoot(workspaceRoot),
        content = fullViewNormalizedContent(file.content),
        defaultWrap = defaultWrap,
    )
}

/** One diff line of a full-view edit tab (`+N|text` style). Pure. */
internal fun fullViewDiffLineText(line: DiffLine): String {
    val num = line.number?.let { "$it|" } ?: ""
    val sign = when (line.kind) {
        DiffKind.Added -> "+"
        DiffKind.Removed -> "-"
        DiffKind.Context -> " "
    }
    return "$sign$num${line.text}"
}

/** Full-view tabs for a multi-file Edit/ApplyPatch/AstEdit: one diff tab
 *  per file, each with its own line set (never glued). Pure. */
internal fun fullViewEditTabs(
    files: List<EditFileDisplay>,
    workspaceRoot: String,
    defaultWrap: Boolean = true,
): List<FullViewTab> = files.map { file ->
    FullViewTab(
        title = file.path.substringAfterLast('/'),
        fullPath = file.path.withoutWorkspaceRoot(workspaceRoot),
        content = file.diffLines.orEmpty().joinToString("\n") { fullViewDiffLineText(it) },
        language = "diff",
        isDiff = true,
        defaultWrap = defaultWrap,
    )
}

/** Attach a compact per-tab input block (the tab's full path) to
 *  multi-file tabs so the full view shows both the tab strip and the
 *  active file's input above its output. Tabs that already declare
 *  their own block are left untouched. Pure. */
internal fun fullViewTabsWithPathInput(tabs: List<FullViewTab>): List<FullViewTab> =
    tabs.map { tab ->
        if (tab.inputBlock != null || tab.fullPath.isBlank()) {
            tab
        } else {
            tab.copy(
                inputBlock = FullViewBlock(
                    content = fullViewNormalizedContent(tab.fullPath),
                    defaultWrap = true,
                ),
            )
        }
    }

/** Active tab clamped to the tab range (null for an empty sheet). */
internal fun fullViewActiveTab(tabs: List<FullViewTab>, active: Int): FullViewTab? {
    if (tabs.isEmpty()) return null
    return tabs[active.coerceIn(0, tabs.lastIndex)]
}

/** Copy payload: always the active tab's content only. */
internal fun fullViewActiveCopyText(tabs: List<FullViewTab>, active: Int): String =
    fullViewActiveTab(tabs, active)?.content.orEmpty()

/** Highest displayed line number of a tab, inclusive. */
internal fun fullViewMaxLineNumber(startLine: Int, lineCount: Int): Int =
    startLine.coerceAtLeast(1) + (lineCount - 1).coerceAtLeast(0)

/** Gutter digit count strictly from the maximum displayed line number. */
internal fun fullViewGutterDigits(startLine: Int, lineCount: Int): Int =
    fullViewMaxLineNumber(startLine, lineCount).toString().length

/**
 * Gutter width: measured mono digit width × digits of the max line number.
 * No two-digit floor: a nine-line file gets a one-digit gutter.
 */
internal fun fullViewGutterWidthDp(
    digitWidthDp: Dp,
    startLine: Int,
    lineCount: Int,
): Dp = digitWidthDp * fullViewGutterDigits(startLine, lineCount)

/** Verbatim lines of a tab body (no trailing empty line from a final `\n`). */
internal fun fullViewContentLines(content: String): List<String> =
    splitVerbatimLines(content)

/** Tab body normalized to verbatim lines joined by `\n`. */
internal fun fullViewNormalizedContent(text: String): String =
    fullViewContentLines(text).joinToString("\n")

/** True for the subagent (`task`) canonical tool: it never opens the
 *  generic full-view sheet in any state (running or settled) — its
 *  only presentation is the native task card plus child-session
 *  drill-in. Pure. */
internal fun isTaskTool(canonicalToolName: String): Boolean =
    canonicalToolName == "task"

/** Whether [canonicalToolName] may open the generic full-view sheet
 *  at all. `task` is excluded unconditionally. Pure. */
internal fun canOpenGenericFullView(canonicalToolName: String): Boolean =
    !isTaskTool(canonicalToolName)

/** Tools whose full view may show a file tab strip: only tools that
 *  can invoke multiple files simultaneously (multi-file read/write/
 *  edit/apply_patch/ast_edit, multi-file grep/ast_grep groups).
 *  bash/shell/eval, single-file tools, single grep and `task` never
 *  create tabs. Pure. */
private val MULTI_FILE_FULL_VIEW_TOOLS = setOf(
    "read",
    "write",
    "edit",
    "apply_patch",
    "ast_edit",
    "grep",
    "ast_grep",
)

/** File count driving the full-view tab strip for one call: the
 *  simultaneous-file count of its family (edit files / write files /
 *  grep groups / read targets), 1 for everything else (including
 *  `task`). Pure. */
internal fun fullViewFileCount(
    canonicalToolName: String,
    editFileCount: Int,
    writeFileCount: Int,
    grepGroupCount: Int,
    readTargetCount: Int,
): Int = when {
    isTaskTool(canonicalToolName) -> 1
    canonicalToolName == "edit" ||
        canonicalToolName == "apply_patch" ||
        canonicalToolName == "ast_edit" -> editFileCount.coerceAtLeast(1)
    canonicalToolName == "write" -> writeFileCount.coerceAtLeast(1)
    canonicalToolName == "grep" ||
        canonicalToolName == "ast_grep" -> grepGroupCount.coerceAtLeast(1)
    canonicalToolName == "read" -> readTargetCount.coerceAtLeast(1)
    else -> 1
}

/** Whether the full view shows a tab strip: a multi-file tool with
 *  more than one simultaneous file. Pure. */
internal fun fullViewShowsTabs(canonicalToolName: String, fileCount: Int): Boolean =
    fileCount > 1 && canonicalToolName in MULTI_FILE_FULL_VIEW_TOOLS

/** Full-view header title: the tool/command name, never a joined
 *  `tool · path` string or a bare file path. Pure. */
internal fun fullViewHeaderTitle(toolTitle: String, activePath: String): String =
    toolTitle.takeIf { it.isNotBlank() } ?: activePath

/** Whether the approval preview may open its full-view dialog: only
 *  non-`task` tools with diff lines or args. Pure (unit-testable
 *  without compose); `task` is excluded via [canOpenGenericFullView]. */
internal fun approvalPreviewCanOpenFull(
    canonicalToolName: String,
    hasDiff: Boolean,
    hasArgs: Boolean,
): Boolean = canOpenGenericFullView(canonicalToolName) && (hasDiff || hasArgs)

/** First line number carried by a read target/path (`src/A.kt:10-55` → 10). */
internal fun fullViewStartLineOf(path: String): Int {
    val colon = path.lastIndexOf(':')
    if (colon <= 0) return 1
    val suffix = path.substring(colon + 1)
    return if (suffix.isNotEmpty() && (suffix[0].isDigit() || suffix[0] == '-')) {
        toolReadStartLine(suffix)
    } else {
        1
    }
}

/** Per-file writes from `details.perFileResults`/`details.files`
 *  or args `files`/`writes`: objects carry `path` + `content`
 *  (aliases `file`/`filepath`/`file_path`/`filename`/`name` and
 *  `text`/`body`); bare strings are paths with no known content.
 *  Empty when no multi/single file entry parses (callers fall back
 *  to the singular `path`+`content` args). */
internal fun writeFilesOf(
    args: Map<String, JsonValue>?,
    detailsRoot: JsonValue.Obj?,
): List<WriteFileDisplay> {
    fun scalarText(value: JsonValue?): String? = when (value) {
        is JsonValue.Str -> value.value
        is JsonValue.Scalar -> value.value
        else -> null
    }
    fun filesOf(value: JsonValue?): List<WriteFileDisplay> {
        val items = (value as? JsonValue.Arr)?.items ?: return emptyList()
        val out = ArrayList<WriteFileDisplay>()
        for (item in items) {
            when (item) {
                is JsonValue.Str -> item.value.trim().takeIf { it.isNotEmpty() }
                    ?.let { out += WriteFileDisplay(path = it, content = "") }
                is JsonValue.Obj -> {
                    val path = listOf("path", "file", "filepath", "file_path", "filename", "name")
                        .firstNotNullOfOrNull { key ->
                            scalarText(item.entries[key])?.trim()?.takeIf { it.isNotEmpty() }
                        } ?: continue
                    val content = listOf("content", "text", "body")
                        .firstNotNullOfOrNull { key -> scalarText(item.entries[key]) }
                        .orEmpty()
                    val diffText = listOf("diff", "patch")
                        .firstNotNullOfOrNull { key -> scalarText(item.entries[key]) }
                    val diffLines = diffText?.let { diffLinesOfText(it) }
                        ?.takeIf { lines -> lines.isNotEmpty() }
                    out += WriteFileDisplay(path = path, content = content, diffLines = diffLines)
                }
                else -> Unit
            }
        }
        return out
    }
    val sources = listOf(
        detailsRoot?.entries?.get("perFileResults"),
        detailsRoot?.entries?.get("files"),
        args?.get("files"),
        args?.get("writes"),
    )
    val direct = sources.firstNotNullOfOrNull { filesOf(it).takeIf { files -> files.isNotEmpty() } }
    if (!direct.isNullOrEmpty()) return direct
    // xd://resolve results carry `applied` as a path array (flat or
    // nested under xdev.inner/sourceResultDetails). Surface those
    // paths as write files so the card gets the `xd resolve <path>` /
    // `xd resolve N files` header and expandable output as a resolution
    // status card.
    val applied = detailsRoot?.let { xdAppliedTargetsOf(it) }.orEmpty()
    val diffLines = if (applied.size == 1) {
        (detailsRoot?.entries?.get("diff") as? JsonValue.Str)?.value
            ?.takeIf { it.isNotBlank() }
            ?.let { diffLinesOfText(it) }
    } else {
        null
    }
    return applied.map { path -> WriteFileDisplay(path = path, content = "", diffLines = diffLines) }
}

/** Write result is engine prose (`Successfully wrote N bytes to
 *  {path}`, resolution service sentences): the path is already in
 *  the header, so drop the success/service lines and keep any
 *  following body lines. Single-line results become "". */
internal fun stripWriteSuccessSentence(text: String): String {
    val lines = text.lineSequence().toList()
    if (lines.isEmpty()) return text
    val rest = if (lines.first().startsWith("Successfully wrote ")) lines.drop(1) else lines
    val kept = rest.filterNot(::isServiceProseLine)
    return kept.dropWhile { it.isBlank() }.dropLastWhile { it.isBlank() }.joinToString("\n")
}

private val READ_SNAPSHOT_HEADER_REGEX = Regex("""^\[([^#\]]+)#([^\]]+)\]\s*$""")
internal val AST_EDIT_SECTION_HEADER_REGEX = Regex("""^(.+?) \(\d+ replacements?\):$""")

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
    // range. The absolute start of a tail window cannot be derived
    // from the returned line count, so render the tail selector
    // verbatim (`path:-3`). An inline `path:N-M` selector needs no
    // suffix here: the path itself already carries it and
    // offset/limit stay absent.
    val range = when {
        offset != null && offset < 0 -> if (limit != null) null else "$offset"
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

/** Range(s) carried by one read-target object: explicit `ranges` /
 *  `range` (strings `"130-150"`, `[start, end]` arrays, or
 *  `{start,end}`/`{from,to}` objects), else a single offset/limit
 *  window (`offset` defaulting to 1 when only `limit` is present). */
private fun readTargetRangesOf(obj: JsonValue.Obj): List<IntRange> {
    fun scalar(value: JsonValue?): Int? = when (value) {
        is JsonValue.Scalar -> value.value.trim().toIntOrNull()
        is JsonValue.Str -> value.value.trim().toIntOrNull()
        else -> null
    }
    fun rangeOf(value: JsonValue?): IntRange? = when (value) {
        is JsonValue.Str -> {
            val parts = value.value.trim().split('-', ',').mapNotNull { it.trim().toIntOrNull() }
            if (parts.size >= 2) parts[0]..parts[1] else parts.firstOrNull()?.let { it..it }
        }
        is JsonValue.Arr -> {
            val parts = value.items.mapNotNull { scalar(it) }
            if (parts.size >= 2) parts[0]..parts[1] else parts.firstOrNull()?.let { it..it }
        }
        is JsonValue.Obj -> {
            val start = scalar(value.entries["start"]) ?: scalar(value.entries["from"])
                ?: scalar(value.entries["offset"])
            val end = scalar(value.entries["end"]) ?: scalar(value.entries["to"])
                ?: scalar(value.entries["limit"])?.let { limit ->
                    start?.let { it + limit - 1 }
                }
            if (start != null && end != null) start..end else start?.let { it..it }
        }
        else -> null
    }
    val explicit = ArrayList<IntRange>()
    for (key in listOf("ranges", "lines")) {
        val items = (obj.entries[key] as? JsonValue.Arr)?.items
        if (items != null && items.isNotEmpty() && items.all { scalar(it) != null }) {
            // Flat `[start, end]` (or `[start, end, start, end, …]`
            // pairs) rather than a list of range entries.
            val numbers = items.mapNotNull { scalar(it) }
            if (numbers.size == 1) {
                explicit += numbers[0]..numbers[0]
            } else {
                var index = 0
                while (index + 1 < numbers.size) {
                    explicit += numbers[index]..numbers[index + 1]
                    index += 2
                }
                if (index < numbers.size) explicit += numbers[index]..numbers[index]
            }
            continue
        }
        items?.forEach { item -> rangeOf(item)?.let { explicit += it } }
    }
    rangeOf(obj.entries["range"])?.let { explicit += it }
    if (explicit.isNotEmpty()) return explicit
    val offset = scalar(obj.entries["offset"])
    val limit = scalar(obj.entries["limit"])
    return if (offset != null || limit != null) {
        val start = offset ?: 1
        val end = if (limit != null) start + limit - 1 else start
        listOf(start..end)
    } else {
        emptyList()
    }
}

/** Formatted read targets for one read call: `details.displayReadTargets`
 *  first, then `details.files`, then args `files`/`paths` (string or
 *  object entries, ranges via [readTargetRangesOf]), else the single
 *  [fallbackLine] (`readBodyLineOf` result). Paths stay as passed. */
internal fun readTargetsOf(
    tool: ToolRun,
    args: Map<String, JsonValue>?,
    fallbackLine: String,
): List<String> = readTargetsOf(tool, args, fallbackLine, parseToolJsonObject(tool.detailsJson))

/** Root-taking overload for [readTargetsOf] (parse-once). */
internal fun readTargetsOf(
    tool: ToolRun,
    args: Map<String, JsonValue>?,
    fallbackLine: String,
    detailsRoot: JsonValue.Obj?,
): List<String> {
    fun targetsOf(value: JsonValue?): List<String> {
        val items = (value as? JsonValue.Arr)?.items ?: return emptyList()
        val out = ArrayList<String>()
        for (item in items) {
            when (item) {
                is JsonValue.Str -> item.value.trim().takeIf { it.isNotEmpty() }?.let { out += it }
                is JsonValue.Obj -> {
                    val path = listOf("path", "file", "filepath", "file_path", "filename", "name")
                        .firstNotNullOfOrNull { key ->
                            (item.entries[key] as? JsonValue.Str)?.value?.trim()
                                ?.takeIf { it.isNotEmpty() }
                        } ?: continue
                    formatReadTarget(path, readTargetRangesOf(item)).takeIf { it.isNotEmpty() }
                        ?.let { out += it }
                }
                else -> Unit
            }
        }
        return out
    }
    val details = detailsRoot
    val fromDetails = targetsOf(details?.entries?.get("displayReadTargets"))
        .ifEmpty { targetsOf(details?.entries?.get("files")) }
    if (fromDetails.isNotEmpty()) return fromDetails.distinct()
    val fromArgs = targetsOf(args?.get("files")).ifEmpty { targetsOf(args?.get("paths")) }
    if (fromArgs.isNotEmpty()) return fromArgs.distinct()
    // Single-file args with offset/limit and no array: the fallback
    // line already carries the clamped range.
    return fallbackLine.trim().takeIf { it.isNotEmpty() }?.let { listOf(it) }.orEmpty()
}

/** Diff lines of one raw per-file diff text: numbered (`-12|old`) or
 *  unnumbered (`+new`) content rows plus `@@` hunk headers as context;
 *  file-header/prose lines drop (mirrors the embedded-line grammar of
 *  [detailsDiffLines] without its JSON wrapper). */
internal fun diffLinesOfText(text: String): List<DiffLine> {
    val out = ArrayList<DiffLine>()
    for (line in splitVerbatimLines(text)) {
        if (line.startsWith("@@")) {
            out += DiffLine(text = line, kind = DiffKind.Context)
            continue
        }
        if (line == "…") {
            out += DiffLine(text = line, kind = DiffKind.Context)
            continue
        }
        val parsed = embeddedDiffLine(line) ?: continue
        // Unnumbered rows are content only inside a real diff text;
        // a leading-space context row needs a digit after the space
        // separator handled by embeddedDiffLine already.
        out += DiffLine(text = parsed.third, kind = parsed.first, number = parsed.second)
    }
    return out
}

/** Per-file edit rows: `details.perFileResults[]` first, then
 *  `details.files[]` (objects with a `diff`/`patch` text, a
 *  `changes[]` before/after list, or bare insertion/deletion
 *  counts), then ast_edit output sections (`<path> (N replacements):`
 *  headers over numbered embedded lines), then args `paths`/`files`
 *  strings (paths only, no per-file diff). Empty for plain single
 *  edits and non-edit tools. */
internal fun editFilesOf(
    tool: ToolRun,
    args: Map<String, JsonValue>?,
    overallDiffLines: List<DiffLine>?,
): List<EditFileDisplay> = editFilesOf(
    tool, args, overallDiffLines, parseToolJsonObject(tool.detailsJson),
)

/** Root-taking overload for [editFilesOf] (parse-once). */
internal fun editFilesOf(
    tool: ToolRun,
    args: Map<String, JsonValue>?,
    overallDiffLines: List<DiffLine>?,
    detailsRoot: JsonValue.Obj?,
): List<EditFileDisplay> {
    val toolName = toolIdentity(tool.name, args).canonicalName
    val isEditFamily = toolName == "edit" || toolName == "apply_patch" || toolName == "ast_edit"
    if (!isEditFamily) return emptyList()
    fun scalarInt(value: JsonValue?): Int? = when (value) {
        is JsonValue.Scalar -> value.value.trim().toIntOrNull()
        is JsonValue.Str -> value.value.trim().toIntOrNull()
        else -> null
    }
    fun filesOf(value: JsonValue?): List<EditFileDisplay> {
        val items = (value as? JsonValue.Arr)?.items ?: return emptyList()
        val out = ArrayList<EditFileDisplay>()
        for (item in items) {
            when (item) {
                is JsonValue.Str -> item.value.trim().takeIf { it.isNotEmpty() }
                    ?.let { out += EditFileDisplay(path = it, stats = DiffStats(0, 0)) }
                is JsonValue.Obj -> {
                    val path = listOf("path", "file", "filepath", "file_path", "filename", "name")
                        .firstNotNullOfOrNull { key ->
                            (item.entries[key] as? JsonValue.Str)?.value?.trim()
                                ?.takeIf { it.isNotEmpty() }
                        } ?: continue
                    val diffText = listOf("diff", "patch")
                        .firstNotNullOfOrNull { key ->
                            (item.entries[key] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() }
                        }
                    val fileWarnings = (item.entries["warnings"] as? JsonValue.Arr)?.items
                        ?.mapNotNull { (it as? JsonValue.Str)?.value?.takeIf { w -> w.isNotBlank() } }
                        .orEmpty()
                    var lines = diffText?.let { diffLinesOfText(it) }?.takeIf { it.isNotEmpty() }
                    if (lines == null) {
                        val changes = (item.entries["changes"] as? JsonValue.Arr)?.items
                        if (changes != null) {
                            val changeLines = ArrayList<DiffLine>()
                            for (change in changes) {
                                val obj = change as? JsonValue.Obj ?: continue
                                val startLine = scalarInt(obj.entries["startLine"])
                                    ?: scalarInt(obj.entries["start_line"])
                                val before = (obj.entries["before"] as? JsonValue.Str)?.value
                                val after = (obj.entries["after"] as? JsonValue.Str)?.value
                                before?.let { text ->
                                    splitVerbatimLines(text).forEachIndexed { index, lineText ->
                                        changeLines += DiffLine(
                                            text = lineText,
                                            kind = DiffKind.Removed,
                                            number = startLine?.plus(index)?.toString(),
                                        )
                                    }
                                }
                                after?.let { text ->
                                    splitVerbatimLines(text).forEachIndexed { index, lineText ->
                                        changeLines += DiffLine(
                                            text = lineText,
                                            kind = DiffKind.Added,
                                            number = startLine?.plus(index)?.toString(),
                                        )
                                    }
                                }
                            }
                            lines = changeLines.takeIf { it.isNotEmpty() }
                        }
                    }
                    val stats = if (lines != null) {
                        diffStatsOf(lines)
                    } else {
                        val added = listOf("insertions", "inserted", "added", "additions")
                            .firstNotNullOfOrNull { key -> scalarInt(item.entries[key]) } ?: 0
                        val removed = listOf("deletions", "deleted", "removed", "removals")
                            .firstNotNullOfOrNull { key -> scalarInt(item.entries[key]) } ?: 0
                        DiffStats(added = added.coerceAtLeast(0), removed = removed.coerceAtLeast(0))
                    }
                    out += EditFileDisplay(path = path, stats = stats, diffLines = lines, warnings = fileWarnings)
                }
                else -> Unit
            }
        }
        return out
    }
    // A candidate counts as substantive only when it carries its own
    // diff lines or non-zero counts. Path-only candidates (e.g. an
    // ast_edit `details.files` list of bare paths) must NOT return
    // early with zero stats: the output sections / overall-diff split
    // below look for their real per-file diffs first, so no file row
    // ever falls back to repeating the entire overall diff.
    fun substantive(files: List<EditFileDisplay>): Boolean =
        files.any { it.diffLines != null || it.stats.added > 0 || it.stats.removed > 0 }
    fun splitOverallByPath(
        lines: List<DiffLine>,
        paths: Set<String>,
    ): Map<String, List<DiffLine>> {
        if (paths.isEmpty()) return emptyMap()
        val segments = LinkedHashMap<String, ArrayList<DiffLine>>()
        var current: String? = null
        for (line in lines) {
            // Blank numbered-less context rows are block separators
            // (`\n\n` between per-file sections), never file content:
            // dropping them keeps a trailing separator out of the
            // non-final file segments.
            if (line.kind == DiffKind.Context && line.number == null && line.text.isBlank()) continue
            val trimmed = line.text.trim()
            val headerPath = if (line.kind == DiffKind.Context && line.number == null) {
                paths.firstOrNull { path -> trimmed == path || trimmed.startsWith("$path ") || trimmed.startsWith("$path:") }
            } else {
                null
            }
            if (headerPath != null) {
                current = headerPath
                segments.getOrPut(headerPath) { ArrayList() }
                continue
            }
            val bucket = current ?: continue
            segments.getOrPut(bucket) { ArrayList() } += line
        }
        return segments
    }
    val details = detailsRoot
    val fromPerFile = filesOf(details?.entries?.get("perFileResults"))
    val fromFiles = filesOf(details?.entries?.get("files"))
    val fromArgsEarly = filesOf(args?.get("paths")).ifEmpty { filesOf(args?.get("files")) }
    val candidates = when {
        substantive(fromPerFile) -> fromPerFile
        substantive(fromFiles) -> fromFiles
        fromPerFile.isNotEmpty() -> fromPerFile
        else -> fromFiles
    }
    if (substantive(candidates)) return candidates
    val knownPaths = (candidates.map { it.path } + fromArgsEarly.map { it.path }).toSet()
    // ast_edit output sections: `<path> (N replacement(s)):` headers
    // (or a bare known-path header) over numbered embedded lines.
    if (toolName == "ast_edit" && tool.output.isNotBlank()) {
        val sections = ArrayList<EditFileDisplay>()
        var currentPath: String? = null
        var currentLines = ArrayList<DiffLine>()
        fun flushSection() {
            val path = currentPath ?: return
            sections += EditFileDisplay(path = path, stats = diffStatsOf(currentLines), diffLines = currentLines.toList())
            currentLines = ArrayList()
        }
        for (line in splitVerbatimLines(tool.output)) {
            val trimmed = line.trim()
            val headerPath = AST_EDIT_SECTION_HEADER_REGEX.matchEntire(trimmed)?.groupValues?.get(1)?.trim()
                ?.takeIf { it.isNotEmpty() }
                ?: trimmed.takeIf { it in knownPaths && it.endsWith(":").not() && ':' !in it }
            if (headerPath != null &&
                (AST_EDIT_SECTION_HEADER_REGEX.matches(trimmed) || (!trimmed.startsWith("+") && !trimmed.startsWith("-")))
            ) {
                flushSection()
                currentPath = headerPath
                continue
            }
            if (currentPath == null) continue
            if (line == "…") {
                currentLines += DiffLine(text = line, kind = DiffKind.Context)
                continue
            }
            val parsed = embeddedDiffLine(line) ?: continue
            if (parsed.second == null) continue
            currentLines += DiffLine(text = parsed.third, kind = parsed.first, number = parsed.second)
        }
        flushSection()
        val withDiffs = sections.filter { !it.diffLines.isNullOrEmpty() }
        if (withDiffs.isNotEmpty()) return sections
        if (sections.isNotEmpty() && overallDiffLines.isNullOrEmpty()) return sections
    }
    // Split the overall diff by per-file header lines when the
    // candidates only named paths: each row then carries exactly its
    // own segment (stats derived from it), never the whole diff.
    if (!overallDiffLines.isNullOrEmpty() && knownPaths.isNotEmpty()) {
        val segments = splitOverallByPath(overallDiffLines, knownPaths)
        val withChanges = segments.values.any { segment ->
            segment.any { it.kind == DiffKind.Added || it.kind == DiffKind.Removed }
        }
        if (withChanges) {
            val orderedPaths = candidates.map { it.path }
                .ifEmpty { fromArgsEarly.map { it.path } }
                .ifEmpty { segments.keys.toList() }
            val split = orderedPaths.map { path ->
                val segmentLines = segments[path]
                EditFileDisplay(
                    path = path,
                    stats = diffStatsOf(segmentLines),
                    diffLines = segmentLines?.takeIf { it.isNotEmpty() },
                )
            }
            if (split.size > 1 || toolName == "ast_edit") return split
            if (candidates.isNotEmpty()) return candidates
        }
    }
    if (candidates.isNotEmpty()) return candidates
    if (fromArgsEarly.size > 1) return fromArgsEarly
    // A lone ast_edit path still renders as a one-row list.
    if (fromArgsEarly.size == 1 && toolName == "ast_edit") return fromArgsEarly
    return emptyList()
}
