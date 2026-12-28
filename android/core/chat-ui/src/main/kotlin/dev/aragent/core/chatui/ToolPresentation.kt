package dev.aragent.core.chatui
import androidx.compose.runtime.Composable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import dev.aragent.core.ui.formatDuration
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** Char budget for the single collapsed input line (variant A). */
private const val COLLAPSED_INPUT_MAX_CHARS = 52

/** Grep header limit: the engine default `limit` and the `N+` cap agree. */
private const val GREP_HEADER_LIMIT_CAP = 100

/** Eval duration facts (slot 3 + fallback) show above this wall time;
 *  package 3 keeps every positive duration (12ms shown like the mockup). */
private const val EVAL_DURATION_FACT_MIN_MS = 0L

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

/** Segment-based start truncation for paths: drop whole leading
 *  `/`-segments (never a mid-segment char cut, never ASCII `...`)
 *  behind a single `…`, e.g. `…/write_demo.txt`. Returns the longest
 *  segment suffix for which [fits] holds; if even the last segment
 *  alone does not fit, returns `…/<last segment>` (the caller clips).
 *  Paths without a `/` are returned unchanged. */
internal fun segmentStartTruncate(path: String, fits: (String) -> Boolean): String {
    if (fits(path)) return path
    val segments = path.split('/').filter { it.isNotEmpty() }
    if (segments.size < 2) return path
    for (start in 1 until segments.size) {
        val candidate = "…/" + segments.subList(start, segments.size).joinToString("/")
        if (fits(candidate)) return candidate
    }
    return "…/" + segments.last()
}

/** Segment-based start truncation with an extension-preserving fallback:
 *  when the last segment alone cannot fit (even `…/name` overflows),
 *  middle-truncate that filename via [middleTruncate] so the extension
 *  stays visible; otherwise keep [segmentStartTruncate] behavior. */
internal fun segmentStartTruncateKeepingExtension(
    path: String,
    fits: (String) -> Boolean,
): String {
    val segmented = segmentStartTruncate(path, fits)
    var result = segmented
    if (!fits(segmented)) {
        val hasDirs = path.contains('/')
        val last = path.substringAfterLast('/')
        val extensionLen = last.lastIndexOf('.').takeIf { it > 0 && it < last.length - 1 }
            ?.let { last.length - it } ?: 0
        val minChars = if (extensionLen > 0) extensionLen + 2 else 4
        if (last.length > minChars) {
            val prefix = if (hasDirs) "…/" else ""
            result = bestExtensionFit(segmented, last, prefix, minChars, fits)
        }
    }
    return result
}

/** Largest `prefix + middleTruncate(last, n)` (n in minChars..last.length-1)
 *  that still fits, binary-searched; [segmented] when none fits. */
private fun bestExtensionFit(
    segmented: String,
    last: String,
    prefix: String,
    minChars: Int,
    fits: (String) -> Boolean,
): String {
    var low = minChars
    var high = last.length - 1
    var best = segmented
    while (low <= high) {
        val mid = (low + high) / 2
        val candidate = prefix + middleTruncate(last, mid)
        if (fits(candidate)) {
            best = candidate
            low = mid + 1
        } else {
            high = mid - 1
        }
    }
    return best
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

/**
 * Complete-JSON parse of a tool details/args object via
 * kotlinx.serialization. Malformed, truncated, or non-object input
 * yields null so callers keep their previous fallbacks; streamed
 * (unterminated) argument previews are handled separately by
 * [partialStringField], not here.
 */
internal fun parseToolJsonObject(source: String): JsonValue.Obj? {
    val element = runCatching { Json.parseToJsonElement(source) }.getOrNull() ?: return null
    return element.toToolJsonValue() as? JsonValue.Obj
}

private fun JsonElement.toToolJsonValue(): JsonValue = when (this) {
    is JsonObject -> JsonValue.Obj(
        entries.associate { (key, value) -> key to value.toToolJsonValue() },
    )
    is JsonArray -> JsonValue.Arr(map { it.toToolJsonValue() })
    is JsonPrimitive -> if (isString) JsonValue.Str(content) else JsonValue.Scalar(content)
}

internal enum class DiffKind { Added, Removed, Context }

@Immutable
internal data class DiffLine(val text: String, val kind: DiffKind, val number: String? = null)

/** Added/removed line counts of a diff, counted over the rendered lines
 *  (the engine `details` carries no counters; OMP counts the same way). */
internal data class DiffStats(val added: Int, val removed: Int)

internal fun diffStatsOf(lines: List<DiffLine>?): DiffStats =
    DiffStats(
        added = lines?.count { it.kind == DiffKind.Added } ?: 0,
        removed = lines?.count { it.kind == DiffKind.Removed } ?: 0,
    )

/** ASCII diff stats (`+12/-3`): only non-zero parts joined by `/`;
 *  empty when the diff adds and removes nothing. */
internal fun formatDiffStats(stats: DiffStats): String {
    if (stats.added <= 0 && stats.removed <= 0) return ""
    val parts = ArrayList<String>(2)
    if (stats.added > 0) parts += "+${stats.added}"
    if (stats.removed > 0) parts += "-${stats.removed}"
    return parts.joinToString("/")
}

/** Suffix name kept for callers/tests; the [formatDiffStats]
 *  form (no leading space, ASCII `-`). */
internal fun formatDiffStatsSuffix(stats: DiffStats): String = formatDiffStats(stats)

internal fun formatDiffStatsSuffix(lines: List<DiffLine>?): String =
    formatDiffStats(diffStatsOf(lines))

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



/** Start-truncate [text] to at most [maxChars] with a leading `…`,
 *  keeping the tail (filename) whole whenever it fits: the kept tail
 *  is exactly the last `maxChars - 1` chars. Non-positive caps and
 *  already-short text return [text] unchanged. */
internal fun startTruncatePath(text: String, maxChars: Int): String {
    if (maxChars <= 0 || text.length <= maxChars) return text
    if (maxChars == 1) return "…"
    return "…" + text.takeLast(maxChars - 1)
}

/** Selected ask option texts (bare, unnumbered) for card tone rendering. */
internal fun askSelectedOptionTexts(presentation: ToolPresentation): Set<String> =
    presentation.askAnswers
        .map { it.substringAfter(". ", missingDelimiterValue = it).trim() }
        .filter { it.isNotEmpty() }
        .toSet()

internal fun formatAskAnswers(answers: List<String>): List<String> =
    answers.map { it.trim() }.filter { it.isNotEmpty() }
        .mapIndexed { index, answer -> "${index + 1}. $answer" }

/** Parse one embedded diff line (`-N:text` plain preview, `-N|text`
 *  numbered, unnumbered `+text`, or the standalone `…` hunk separator)
 *  to its (kind, number, text); null for non-diff lines. */
private fun embeddedDiffLine(line: String): Triple<DiffKind, String?, String>? {
    if (line == "…") return Triple(DiffKind.Context, null, line)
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

private val APPLY_PATCH_OK_REGEX = Regex("""^(add|update|delete|move) .+: ok$""")
private val AST_EDIT_STAGED_LABEL_REGEX = Regex("""^AST Edit: \d+ replacements? in \d+ files?$""")
private val NUMBERED_DIFF_ROW_REGEX = Regex("""^[+\- ]\d+\|""")

/** Engine service-prose lines that must never reach a card body
 *  (`Applied: …`, `Discarded: …`, `Reason: …`, bare status words). */
private fun isServiceProseLine(line: String): Boolean {
    val lower = line.trim().lowercase()
    return lower == "applied" || lower == "rejected" || lower == "reason" ||
        lower.startsWith("reason:") || lower.startsWith("applied:") ||
        lower.startsWith("rejected:") || lower.startsWith("discarded:")
}

/** Drop xd:// resolution service sentences from visible text. */
internal fun stripXdServiceSentences(text: String): String {
    if (text.isEmpty()) return text
    val kept = splitVerbatimLines(text).filterNot(::isServiceProseLine)
    return kept.dropWhile { it.isBlank() }.dropLastWhile { it.isBlank() }.joinToString("\n")
}

/** Drop ast_edit output section headers (`<path> (N replacements):`)
 *  from visible text: the per-file rows already carry the path. */
internal fun stripAstEditSectionHeaders(text: String): String {
    if (text.isEmpty()) return text
    var droppedAny = false
    val kept = ArrayList<String>()
    for (line in splitVerbatimLines(text)) {
        if (AST_EDIT_SECTION_HEADER_REGEX.matches(line.trim())) droppedAny = true else kept += line
    }
    if (!droppedAny) return text
    return kept.dropWhile { it.isBlank() }.dropLastWhile { it.isBlank() }.joinToString("\n")
}

/** True when [text] carries only success tokens (`ok`, one per line,
 *  blank separators ignored): single write/edit returns `ok`, batch edit
 *  returns `ok\n\nok`. */
private fun isOkOnlyOutput(text: String): Boolean {
    val lines = text.lineSequence().filter { it.isNotBlank() }.toList()
    return lines.isNotEmpty() && lines.all { it.trim().equals("ok", ignoreCase = true) }
}

/** Drop successful `apply_patch` per-op lines (`add <path>: ok`, …) from
 *  the visible primary text; the raw [ToolPresentation.outputText] keeps
 *  them. Caller gates on success so failure lines always survive. */
internal fun stripApplyPatchOkLines(text: String): String {
    if (text.isEmpty()) return text
    val kept = splitVerbatimLines(text).filterNot { APPLY_PATCH_OK_REGEX.matches(it) || isServiceProseLine(it) }
    return kept.dropWhile { it.isBlank() }.dropLastWhile { it.isBlank() }.joinToString("\n")
}

/** Drop the model-facing staged-ast_edit instruction line and the
 *  duplicate `AST Edit: N replacements in M files` label from the visible
 *  primary text; per-file sections and `Parse issues:` text survive. */
internal fun stripStagedAstEditInstructionLines(text: String): String {
    if (text.isEmpty()) return text
    val kept = splitVerbatimLines(text).filterNot { line ->
        val trimmed = line.trim()
        trimmed.startsWith("Staged as a proposal") || AST_EDIT_STAGED_LABEL_REGEX.matches(trimmed)
    }
    return kept.dropWhile { it.isBlank() }.dropLastWhile { it.isBlank() }.joinToString("\n")
}

/** One structured `web_search` source from engine `details.sources`. */
@Immutable
internal data class WebSource(
    val title: String,
    val url: String,
    val snippet: String = "",
)

@Immutable
internal data class ToolPresentation(
    val header: String,
    val inputText: String,
    val outputText: String,
    val diffLines: List<DiffLine>?,
    /** True when engine `details.diff` was present even if blank (no-op
     *  overwrite): distinguishes an empty diff from a missing one so UI
     *  does not synthesize all-added lines for unchanged `write`. */
    val detailsDiffPresent: Boolean = false,
    val primaryText: String,
    /** Variant A single semantic input line for the collapsed card. */
    val collapsedInput: String,
    val argsText: String,
    // Expanded payload only (write content / think thoughts / eval code /
    // apply_patch input without a synthesized diff); "" otherwise.
    // Metadata that is not the payload lives in [factsLines].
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
    /** Formatted read targets (`path` / `path:130-150,200-210`) from
     *  `details.displayReadTargets` / `details.files`, else args
     *  `files`/`paths`/`path` (see [readTargetsOf]); empty for
     *  non-read tools. Header count and expanded list read this. */
    val readTargets: List<String> = emptyList(),
    /** Content line count for a single-file read (slot-3 `NL` label);
     *  null for multi-file reads, non-read tools, or empty output. */
    val readLineCount: Int? = null,
    /** Per-file edit rows for multi-file edits / ast_edit (see
     *  [editFilesOf]); empty for single-file edits and other tools,
     *  where the card synthesizes one row from [collapsedInput]. */
    val editFiles: List<EditFileDisplay> = emptyList(),
    /** Per-file writes for `write` calls (see [writeFilesOf]);
     *  single-element for a plain `path`+`content` write, empty
     *  for other tools and xd:// resolution cards. */
    val writeFiles: List<WriteFileDisplay> = emptyList(),
    /** Numbered ask answers (`1. <answer>`, …) from details/output
     *  (see [askAnswersOf]); empty for non-ask tools and cancelled
     *  asks. */
    val askAnswers: List<String> = emptyList(),
    /** Raw engine ask output verbatim for the first expanded output
     *  container; "" when absent/blank, cancelled, or non-ask (the
     *  card then falls back to the questions-only [primaryText]). */
    val askRawOutput: String = "",
    /** Compact facts projected from engine `details` only (see
     *  [detailsFactsOf]); also merged into [factsLines]. Empty when
     *  no projected field is present — never parsed from output. */
    val detailsFacts: List<String> = emptyList(),
    /** Unified warnings projection (see [buildToolWarnings]). */
    val warnings: ToolWarnings = ToolWarnings(),
    /** Scalar non-default metadata facts shown as header segments after
     *  the collapsed input (`key: value` segments); empty = none. */
    val factsLines: List<String> = emptyList(),
    /** Bold header name segment (no trailing colon); "" only for manually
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
    /** Structured web_search sources from engine `details.sources` (see
     *  [webSourcesOf]); empty when absent, malformed, or non-web_search. */
    val sources: List<WebSource> = emptyList(),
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
    /** Canonical identity from [toolIdentity]: lowercased tool name
     *  after xd:// normalization (`xd://resolve` -> `write` /
     *  `apply_patch`, `write` to an xd:// device likewise); "" only
     *  for manually constructed presentations. Card/registry lookups
     *  key on this instead of re-deriving from the raw name. */
    val canonicalToolName: String = "",
    /** xd:// resolution device targeted by this call, or null. */
    val xdDevice: XdDevice? = null,
    /** Details-derived shell/eval failure (nonzero exit, timed out,
     *  or cancelled in engine details) even when `isError` is false;
     *  see [detailsFailureOf]. */
    val detailsFailed: Boolean = false,
    /** True while an `ast_edit` call is only staged (see
     *  [isAstEditStaged]); extracted once in [buildToolPresentation]
     *  so cards never re-parse details per file. */
    val isStaged: Boolean = false,
    /** Per-question `hint` lines of an ask call, in question order
     *  (see [askQuestionsOf]); the card renders them muted. Empty
     *  for non-ask tools and questions without a hint. */
    val askHints: List<String> = emptyList(),
)

/**
 * xd:// resolution device a call targets. Rust names the devices
 * `xd://resolve` (apply) and `xd://reject` (discard)
 * (`RESOLVE_DEVICE_PATH`/`REJECT_DEVICE_PATH` in
 * crates/pi-agent/src/tools/pending.rs); they are write/read
 * *targets*, not tool names — the timeline call is `write` with
 * `path` set to the device, and only legacy/custom streams surface
 * the device as the tool name itself. [toolIdentity] normalizes
 * both shapes in one place.
 */
internal enum class XdDevice { Resolve, Reject }

/** Normalized identity of a tool call: [canonicalName] for spec /
 *  header / presentation dispatch, [normalizedName] = last-segment
 *  lowercased name (the details-facts/staged normalization), and
 *  the xd:// device when targeted. */
internal data class ToolIdentity(
    val canonicalName: String,
    val normalizedName: String,
    val xdDevice: XdDevice? = null,
)

/** Device for an exact (trimmed, case-insensitive) xd:// path, else
 *  null. Mirrors the Rust `parse_xd_target` constants: only the
 *  bare `resolve`/`reject` devices, never `xd://<ns>/<tool>`. */
internal fun xdDeviceOfPath(path: String?): XdDevice? = when (path?.trim()?.lowercase()) {
    "xd://resolve" -> XdDevice.Resolve
    "xd://reject" -> XdDevice.Reject
    else -> null
}

/** Display label for an xd resolution device (§6): `xd://resolve`
 *  renders as `Apply AST`, `xd://reject` as `Discard AST`, matching
 *  the actual call semantics rather than the raw device path. */
internal fun xdDeviceDisplayName(device: XdDevice): String = when (device) {
    XdDevice.Resolve -> "Apply AST"
    XdDevice.Reject -> "Discard AST"
}

/** Whether an eval language is the default Python runner (`py`/`python`,
 *  case-insensitive); default languages are never rendered as facts or
 *  header segments (§6). */
internal fun isDefaultEvalLanguage(language: String?): Boolean =
    language?.trim()?.lowercase() in setOf("py", "python")

/** Compact line-count label (`13L`). */
internal fun lineCountLabel(count: Int): String = "${count}L"

/** Copy-output noise filter: drops a leading `ok` line and the
 *  leading `Note:` notice block (engine notices before real content),
 *  trimming outer blank lines. `Note:` lines inside real content
 *  (file/code text) are preserved. */
internal fun stripOutputNoise(text: String): String {
    val lines = text.split('\n')
    var start = 0
    while (start < lines.size && lines[start].isBlank()) start++
    if (start < lines.size && lines[start].trim().equals("ok", ignoreCase = true)) start++
    while (start < lines.size && lines[start].trimStart().startsWith("Note:")) start++
    return lines
        .subList(start, lines.size)
        .dropWhile { it.isBlank() }
        .dropLastWhile { it.isBlank() }
        .joinToString("\n")
}

/**
 * Shared tool-identity normalization (single source of truth for
 * [toolDisplayName], header rendering, [buildToolPresentation],
 * [detailsFactsOf], and the registry lookup):
 * - device as tool name (`xd://resolve`/`xd://reject`), or as the
 *   `path` arg of a `write` call -> resolution device;
 * - resolve carrying `patch`/`input`/`diff` args ->
 *   `apply_patch` semantics (diff-body card); otherwise resolve ->
 *   `write` (clean write/edit status card: header target comes
 *   from applied details, never the literal device path or the
 *   reason content);
 * - reject -> `write` semantics; no status word is shown;
 * - every other name (including `xd://<ns>/<tool>`) keeps its full
 *   lowercased name, preserving the generic fallback/display
 *   humanization those custom names have today.
 */
internal fun toolIdentity(toolName: String, args: Map<String, JsonValue>? = null): ToolIdentity {
    val name = toolName.trim().lowercase()
    val normalized = name.substringAfter("://").substringAfterLast('/')
    val device = xdDeviceOfPath(name) ?: if (name == "write") {
        val path = listOf("path", "file_path", "file", "filename")
            .firstNotNullOfOrNull { key ->
                (args?.get(key) as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() }
            }
        xdDeviceOfPath(path)
    } else {
        null
    }
    if (device == null) return ToolIdentity(canonicalName = name, normalizedName = normalized)
    val carriesPatch = listOf("patch", "input", "diff").any { key ->
        (args?.get(key) as? JsonValue.Str)?.value?.isNotBlank() == true
    }
    val canonical = when (device) {
        XdDevice.Reject -> "write"
        XdDevice.Resolve -> if (carriesPatch) "apply_patch" else "write"
    }
    return ToolIdentity(canonicalName = canonical, normalizedName = normalized, xdDevice = device)
}

/** First present details array at root, `sourceResultDetails`, or
 *  `xdev.inner(.sourceResultDetails)` — the engine writes resolve
 *  details flat (`applied`/`failed` at root) while the pi-agent
 *  pending dispatch nests the source result under `xdev.inner`. */
private fun xdDetailsArrayOf(root: JsonValue.Obj, key: String): List<JsonValue>? {
    fun arrOf(obj: JsonValue.Obj?): List<JsonValue>? =
        (obj?.entries?.get(key) as? JsonValue.Arr)?.items
    val inner = (root.entries["xdev"] as? JsonValue.Obj)
        ?.entries?.get("inner") as? JsonValue.Obj
    return arrOf(root)
        ?: arrOf(root.entries["sourceResultDetails"] as? JsonValue.Obj)
        ?: arrOf(inner)
        ?: arrOf(inner?.entries?.get("sourceResultDetails") as? JsonValue.Obj)
}

/** Applied file paths of an xd://resolve result (see
 *  [xdDetailsArrayOf]); empty when no applied array is present. */
internal fun xdAppliedTargetsOf(root: JsonValue.Obj): List<String> =
    xdDetailsArrayOf(root, "applied")
        ?.mapNotNull { (it as? JsonValue.Str)?.value?.trim()?.takeIf { path -> path.isNotEmpty() } }
        .orEmpty()

/** Failed-entry count of an apply/resolve result (see
 *  [xdAppliedTargetsOf] for the shapes searched). */
internal fun xdFailedCountOf(root: JsonValue.Obj): Int =
    xdDetailsArrayOf(root, "failed")?.size ?: 0

/** [xdAppliedTargetsOf] over raw details JSON; empty when absent. */
internal fun xdAppliedTargetsOf(detailsJson: String): List<String> {
    if (detailsJson.isBlank()) return emptyList()
    val root = parseToolJsonObject(detailsJson) ?: return emptyList()
    return xdAppliedTargetsOf(root)
}

/**
 * Clean collapsed target for an xd:// resolution card: never the
 * literal device path and never the one-sentence reason content.
 * Resolve shows the resolved file names from details (else the
 *  patch path for apply_patch semantics); reject shows nothing.
 *  The card title is `Xd`, so no service status word is needed
 *  here. Pure over the parsed args snapshot.
 */
internal fun xdCollapsedInput(
    identity: ToolIdentity,
    args: Map<String, JsonValue>?,
    tool: ToolRun,
): String = xdCollapsedInput(identity, args, tool, parseToolJsonObject(tool.detailsJson))

/** Root-taking overload for [xdCollapsedInput] (parse-once). */
internal fun xdCollapsedInput(
    identity: ToolIdentity,
    args: Map<String, JsonValue>?,
    tool: ToolRun,
    detailsRoot: JsonValue.Obj?,
): String = when (identity.xdDevice) {
    XdDevice.Reject -> ""
    XdDevice.Resolve -> {
        val applied = detailsRoot?.let { xdAppliedTargetsOf(it) }.orEmpty()
        val patchPath = if (identity.canonicalName == "apply_patch") {
            verbatimStringArg(args, "patch", "input", "diff")?.let { pathFromPatch(it) }
        } else {
            null
        }
        applied.joinToString("; ").takeIf { applied.isNotEmpty() } ?: patchPath.orEmpty()
    }
    null -> ""
}

internal fun buildToolPresentation(
    tool: ToolRun,
    grepSkippedLabel: (Int) -> String = { count -> "$count skipped" },
    customAnswerLabel: (String) -> String = { text -> "✓ Custom answer: $text" },
    factsLabels: DetailsFactsLabels = DetailsFactsLabels.Default,
): ToolPresentation {
    val args = parseToolArgs(tool.args)
    // Details JSON is parsed exactly once here; every projection
    // below consumes [detailsRoot] through its root overload.
    val detailsRoot = parseToolJsonObject(tool.detailsJson)
    val astEditStaged = isAstEditStaged(tool, detailsRoot)
    // Shared xd:// identity: [toolName] below is the canonical name
    // (`write`/`apply_patch` for resolution devices), so every
    // per-tool branch sees the clean write/edit semantics while the
    // raw name survives only in [ToolIdentity.normalizedName].
    // Streaming fallback: an unterminated args preview may carry the
    // device path before complete JSON parses.
    var identity = toolIdentity(tool.name, args)
    if (identity.xdDevice == null && tool.name.equals("write", ignoreCase = true)) {
        val streamedPath = partialStringField(tool.args, "path", "file_path", "file", "filename")
            ?: partialStringField(tool.argsPreview, "path", "file_path", "file", "filename")
        if (xdDeviceOfPath(streamedPath) != null) {
            val streamedArgs = (args ?: emptyMap()) + ("path" to JsonValue.Str(streamedPath.orEmpty()))
            identity = toolIdentity(tool.name, streamedArgs)
        }
    }
    val toolName = identity.canonicalName
    val xdDevice = identity.xdDevice
    val parsedWriteFiles = if (toolName == "write" && xdDevice != XdDevice.Reject) {
        writeFilesOf(args, detailsRoot)
    } else {
        emptyList()
    }
    val hasDiffArgs = args?.let { parsed ->
        listOf("oldText", "old_string", "old_text", "old", "oldStr", "newText", "new_string", "new_text", "new", "newStr")
            .any { key -> parsed.containsKey(key) }
    } == true
    val isDiffEdit = toolName == "edit" &&
        (hasDiffArgs || tool.editContextBefore.isNotBlank() || tool.editContextAfter.isNotBlank())
    // Engine details.diff (numbered `-12|old`/`+13|new`/` 12|ctx` lines)
    // wins over the args-synthesized diff when present.
    val detailsDiffPresent = detailsRoot?.entries?.get("diff") is JsonValue.Str
    val detailsDiff = detailsDiffLines(detailsRoot)
    // ast_edit carries no details.diff: its visual diff comes from the
    // embedded `-N:text`/`+N:text` output lines (engine model lines),
    // falling back to structured details.changes before/after pairs.
    val astEditDiff = if (toolName == "ast_edit" && detailsDiff == null) {
        astEditDiffLines(detailsRoot, tool.output)
    } else {
        null
    }
    val synthesizeDiff = isDiffEdit ||
        (detailsDiff == null && astEditDiff == null && toolName in setOf("apply_patch", "ast_edit") &&
            (hasDiffArgs || tool.editContextBefore.isNotBlank() || tool.editContextAfter.isNotBlank()))
    // xd://resolve with patch/input args (canonical apply_patch):
    // the patch text is the diff source when no engine
    // details.diff arrived (real apply_patch calls keep their
    // existing details/payload paths untouched).
    val xdPatchDiff = if (xdDevice == XdDevice.Resolve && toolName == "apply_patch" &&
        detailsDiff == null && astEditDiff == null
    ) {
        verbatimStringArg(args, "patch", "input", "diff")?.takeIf { it.isNotBlank() }
            ?.let { diffLinesOfText(it) }?.takeIf { it.isNotEmpty() }
    } else {
        null
    }
    val rawDiffLines = detailsDiff ?: astEditDiff ?: xdPatchDiff ?: if (synthesizeDiff) buildEditDiffLines(tool, args) else null
    // While the tool still streams, trailing removals/`@@` headers are
    // partial hunks whose additions have not arrived yet; showing them
    // flashes removals that may vanish (OMP stabilizeStreamingPreviews).
    val allDiffLines = if (tool.running && rawDiffLines != null) {
        stabilizeStreamingDiffLines(rawDiffLines)
    } else {
        rawDiffLines
    }
    // Presentation treats every error (benign skips included) as a
    // failure; [ToolRun.isBenignSkip] stays logic-only (digest counts).
    val failedEdit = isDiffEdit && tool.isError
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
            isOkOnlyOutput(tool.output)
    ) {
        ""
    } else {
        tool.output
    }
    val todoText = if (toolName == "todo") todoExpandedText(detailsRoot, args, tool.args) else null
    val detailsPath = detailsStringField(detailsRoot, "path", "file_path", "file", "filename")
    val rawCollapsedInput = collapsedInputLine(
        toolName = toolName,
        args = args,
        tool = tool,
        detailsPath = detailsPath,
    )
    // Resolution cards are status cards: applied targets / status
    // word only, never the literal xd:// path the generic
    // collapsed logic would surface (see [xdCollapsedInput]).
    val collapsedInput = if (xdDevice != null) {
        if (xdDevice == XdDevice.Reject || parsedWriteFiles.size > 1) {
            ""
        } else {
            xdCollapsedInput(identity, args, tool, detailsRoot)
                .ifBlank { parsedWriteFiles.firstOrNull()?.path.orEmpty() }
        }
    } else if (parsedWriteFiles.size > 1) {
        // Multi-file write: the header carries the file count and
        // each file gets its own container; no single path prefix.
        ""
    } else {
        rawCollapsedInput
    }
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
    val askQuestions = if (toolName == "ask") askQuestionsOf(args, tool) else emptyList()
    val primaryTextRaw = when {
        todoText != null -> todoText
        toolName == "todo" -> withoutTodoProgressOnlyLines(outputText)
        failedEdit -> inputText
        partialPreview != null && !hasPartialOutput -> partialPreview
        toolName == "think" && outputText.trim().let { it.length >= 3 && it.all { c -> c == '-' } } -> ""
        toolName == "write" -> stripWriteSuccessSentence(outputText)
        toolName == "read" -> stripReadSnapshotHeader(outputText, readPathHint)
        toolName == "grep" -> grepTreeText(outputText) ?: stripGrepTechnicalNotices(outputText)
        toolName == "ask" -> askCardText(tool, askQuestions, detailsRoot, customAnswerLabel, outputText)
        toolName == "web_search" && tool.isError && outputText.isBlank() ->
            detailsStringField(detailsRoot, "error", "message", "error_message", "errorMessage").orEmpty()
        toolName == "apply_patch" && !tool.isError -> stripApplyPatchOkLines(outputText)
        astEditStaged -> stripStagedAstEditInstructionLines(outputText)
        else -> outputText
    }
    val primaryText = when {
        xdDevice != null -> stripXdServiceSentences(primaryTextRaw)
        toolName == "ast_edit" -> stripAstEditSectionHeaders(primaryTextRaw)
        else -> primaryTextRaw
    }
    val todoPrimaryText = if (toolName == "todo") dedentTodoLines(primaryText) else primaryText
    // Write-canonical resolution suppresses the reason-content
    // payload (no raw args dump); apply_patch semantics keep the
    // patch payload via the normal branch when no diff covers it.
    val argsText = if (xdDevice != null && toolName == "write") {
        ""
    } else {
        payloadPresentation(
            toolName = toolName,
            args = args,
            hasDiff = isDiffEdit || allDiffLines != null,
        )
    }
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
    val readTargets = if (toolName == "read") {
        readTargetsOf(tool, args, readBodyLine, detailsRoot)
    } else {
        emptyList()
    }
    val readLineCount = if (toolName == "read" && readTargets.size <= 1 && outputText.isNotBlank()) {
        splitVerbatimLines(singleDiffPrimaryText).size.takeIf { it > 0 }
    } else {
        null
    }
    val editFiles = editFilesOf(tool, args, allDiffLines, detailsRoot)
    val writeFiles = parsedWriteFiles.ifEmpty {
        if (toolName == "write" && xdDevice != XdDevice.Reject) {
            // Never surface the literal xd:// device as a path
            // (running resolve with no applied targets yet).
            val path = collapsedInput.ifBlank { readPathHint.orEmpty() }.trim()
                .takeIf { xdDeviceOfPath(it) == null } ?: ""
            if (path.isNotEmpty()) listOf(WriteFileDisplay(path, argsText)) else emptyList()
        } else {
            emptyList()
        }
    }
    val askAnswers = if (toolName == "ask") askAnswersOf(tool, customAnswerLabel, detailsRoot) else emptyList()
    // Raw engine ask output (verbatim `tool.output`, or live partial
    // output in [outputText] while running) for the first expanded
    // container; cancelled asks never carry raw error prose there.
    val askRawOutput = if (toolName == "ask" && !isAskBodyCancelled(tool)) {
        outputText.takeIf { it.isNotBlank() }.orEmpty()
    } else {
        ""
    }
    val detFacts = detailsFactsOf(toolName, detailsRoot, factsLabels, args).let { facts ->
        val fallback = toolDurationFallbackFact(toolName, tool.durationMs, facts)
        if (fallback == null) facts else facts + fallback
    }
    val factsLines = mergeFacts(
        factsPresentation(
            toolName = toolName,
            args = args,
            collapsedInput = collapsedInput,
            detailsRoot = detailsRoot,
        ),
        detFacts,
    )
    // xd://resolve|reject cards are resolution status cards; show
    // them as `xd resolve` / `xd reject` matching the actual call
    // rather than inheriting the canonical Write/Edit label, while
    // keeping canonical tool semantics below.
    val displayName = xdDevice?.let { xdDeviceDisplayName(it) } ?: toolDisplayName(toolName)
    val grepParsed = if (toolName == "grep") grepGroupsOf(outputText) else null
    val astGrepParsed = if (toolName == "ast_grep") astGrepGroupsOf(outputText) else null
    val webSources = if (toolName == "web_search") webSourcesOf(detailsRoot) else emptyList()
    // Header match count is a grep-only segment; ast_grep stays a
    // single `pattern in path` token (its count lives in the body).
    val grepMatchCountForHeader = grepParsed?.groups?.sumOf { it.matches.size } ?: 0
    val headerParts = applyDetailsSummaryBadge(
        headerPartsPresentation(
            toolName = toolName,
            displayName = displayName,
            args = args,
            tool = tool,
            collapsedInput = collapsedInput,
            targetLine = targetLine,
            outputText = outputText,
            grepMatchCount = grepMatchCountForHeader,
            grepSkippedLabel = grepSkippedLabel,
            readTargets = readTargets,
            writeFiles = writeFiles,
            detailsRoot = detailsRoot,
        ),
        detailsRoot,
    )
    val diffSuffix = formatDiffStatsSuffix(allDiffLines)
    val header = renderHeaderPlain(headerParts.name, headerParts.segments, headerParts.firstJoiner) +
        if (diffSuffix.isEmpty()) "" else " $diffSuffix"
    val todoBeforeDoneTitles = if (toolName == "todo") {
        computeTodoBeforeDoneTitles(tool, args, singleDiffPrimaryText, detailsRoot)
    } else {
        emptySet()
    }
    val todoCounts = if (toolName == "todo") {
        todoCountsOf(detailsRoot, singleDiffPrimaryText, todoBeforeDoneTitles)
    } else {
        null
    }
    // apply_patch aggregate diffs lead with a bare `<path>` context row
    // that repeats the card path; drop it from the presented overall
    // diff only (split/stats above still see the header rows).
    val presentedDiffLines = if (toolName == "apply_patch" && !allDiffLines.isNullOrEmpty()) {
        val first = allDiffLines.first()
        val pathLike = first.kind == DiffKind.Context && first.number == null
        val notDiffPrefixed = !first.text.startsWith("+") && !first.text.startsWith("-") && !first.text.startsWith(" ")
        val barePath = pathLike && first.text.isNotBlank() && notDiffPrefixed
        if (barePath) allDiffLines.drop(1) else allDiffLines
    } else {
        allDiffLines
    }
    return ToolPresentation(
        header = header,
        inputText = inputText,
        outputText = outputText,
        diffLines = presentedDiffLines,
        detailsDiffPresent = detailsDiffPresent,
        primaryText = singleDiffPrimaryText,
        collapsedInput = collapsedInput,
        argsText = argsText,
        targetLine = targetLine,
        fullCommand = fullCommand,
        readBodyLine = readBodyLine,
        readTargets = readTargets,
        readLineCount = readLineCount,
        editFiles = editFiles,
        writeFiles = writeFiles,
        askAnswers = askAnswers,
        askRawOutput = askRawOutput,
        detailsFacts = detFacts,
        warnings = buildToolWarnings(toolName, detailsRoot),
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
        images = toolImagesFromDetails(detailsRoot),
        sources = webSources,
        grepGroups = grepParsed?.groups ?: astGrepParsed?.groups ?: emptyList(),
        // ast_grep groups reuse the grep slots; its query is a pattern
        // (regex fragment), never a literal highlight query.
        grepQuery = if (toolName == "grep") grepQueryOf(args, tool) else null,
        grepPath = if (toolName == "grep" || toolName == "ast_grep") {
            verbatimStringArg(args, "path")?.trim()?.takeIf { it.isNotEmpty() && it != "." }
        } else {
            null
        },
        grepTrailer = grepParsed?.trailer?.mapNotNull(::cleanGrepLine) ?: astGrepParsed?.trailer ?: emptyList(),
        canonicalToolName = toolName,
        xdDevice = xdDevice,
        detailsFailed = detailsFailureOf(toolName, detailsRoot),
        isStaged = astEditStaged,
        askHints = askQuestions.mapNotNull { it.hint },
    )
}

/** Header verb for a tool: plain names capitalized as before, with
 *  `ast_grep`/`ast_edit` mapped to `AST grep`/`AST edit` and any
 *  other snake_case name humanized (underscores to spaces, so
 *  `web_search` -> `Web search`) so no header ever
 *  shows snake_case or a trailing colon. Display names are unified
 *  sentence case (`Web search`, `AST grep`, `AST edit`); xd://
 *  resolution devices display as `xd resolve` / `xd reject`
 *  matching the actual call, never the literal device path; other
 *  `xd://` names strip the
 *  scheme and humanize the last path segment (underscores/hyphens
 *  to spaces, first letter capitalized), e.g.
 *  `xd://demo_tools/do_thing` -> `Do thing`. The card target
 *  segment still comes from the existing collapsed-input logic. */
internal fun toolDisplayName(toolName: String): String {
    val identity = toolIdentity(toolName)
    identity.xdDevice?.let { return xdDeviceDisplayName(it) }
    val effectiveName = toolName
    if (!effectiveName.contains("://")) {
        // Sentence case: lowercase first so all-caps stream names
        // (`APPLY_PATCH`, `BASH`) display as `Apply patch` / `Bash`.
        val lowered = effectiveName.lowercase()
        return when (lowered) {
            "ast_grep" -> "AST grep"
            "ast_edit" -> "AST edit"
            "think" -> "Note"
            "xd-resolve" -> "Apply AST"
            "xd-reject" -> "Discard AST"
            else -> lowered.replace('_', ' ').replaceFirstChar { it.uppercase() }
        }
    }
    val lastSegment = toolName.substringAfter("://").substringAfterLast('/')
    val humanized = lastSegment.lowercase().replace('_', ' ').replace('-', ' ').trim()
    return humanized.ifBlank { toolName }.replaceFirstChar { it.uppercase() }
}

/** Coloring class of a header segment: argument values render plain,
 *  meta segments (counts, flags, facts) render dim. */
internal enum class HeaderTokenKind { Value, Meta }

@Immutable
internal data class HeaderToken(val text: String, val kind: HeaderTokenKind)

/** Header parts of the tool card: bold [HeaderParts.name] (no trailing
 *  colon), ordered [HeaderParts.segments] joined by single spaces, and
 *  parallel coloring kinds mirrored as [HeaderParts.tokens] (`Value`
 *  args vs `Meta` counts/flags). Per-tool schemes: edit/apply_patch/
 *  ast_edit/write `Name <relpath>`; read `Read (<n> file/files)` (no
 *  path); glob `Glob <pattern> <count?> <relpath?>`; bash/shell
 *  `Bash $ <cmd>`; grep `Grep <pattern> in <relpath?> <matches?>
 *  <skipped?>`; ast_grep `AstGrep <pattern> <relpath?>`;
 *  eval `Eval <language>`; todo `Todo <current item>`; think
 *  name only; web_search/web_fetch `Name <query|url>`; default
 *  `Name <target>` when a target exists, else `Name`. Glob's count is
 *  the non-blank output lines; grep's is the parsed match count.
 *  Count segments stay fixed header tokens (never truncated with the
 *  value segments). */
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

/** §7 ToolDetails `summary_badge`: the only custom slot-3 result channel;
 *  replaces the last Meta segment (or appends when none exists). */
private fun applyDetailsSummaryBadge(parts: HeaderParts, detailsRoot: JsonValue.Obj?): HeaderParts {
    val badge = (detailsRoot?.entries?.get("summary_badge") ?: detailsRoot?.entries?.get("summaryBadge"))
        ?.let { (it as? JsonValue.Str)?.value?.trim() }
        ?.takeIf { it.isNotEmpty() }
        ?: return parts
    val tokens = parts.tokens()
    val metaIndex = tokens.indexOfLast { it.kind == HeaderTokenKind.Meta }
    val updated = if (metaIndex >= 0) {
        tokens.mapIndexed { index, token ->
            if (index == metaIndex) HeaderToken(badge, HeaderTokenKind.Meta) else token
        }
    } else {
        tokens + HeaderToken(badge, HeaderTokenKind.Meta)
    }
    return parts.copy(segments = updated.map { it.text }, kinds = updated.map { it.kind })
}

/** Plain rendering of header parts (no diff suffix, no facts): segments
 *  separated by single spaces (OMP grammar, no pipe joiner). */
internal fun renderHeaderPlain(name: String, segments: List<String>, firstJoiner: String): String =
    if (segments.isEmpty()) {
        name
    } else {
        name + firstJoiner + segments.joinToString(" ")
    }

@Suppress("LongParameterList")
internal fun headerPartsPresentation(
    toolName: String,
    displayName: String,
    args: Map<String, JsonValue>?,
    tool: ToolRun,
    collapsedInput: String,
    targetLine: String,
    outputText: String,
    grepMatchCount: Int = 0,
    grepSkippedLabel: (Int) -> String = { count -> "$count skipped" },
    readTargets: List<String> = emptyList(),
    writeFiles: List<WriteFileDisplay> = emptyList(),
    detailsRoot: JsonValue.Obj? = null,
): HeaderParts {
    fun intArg(key: String, default: Int): Int = when (val value = args?.get(key)) {
        is JsonValue.Scalar -> value.value.trim().toIntOrNull() ?: default
        is JsonValue.Str -> value.value.trim().toIntOrNull() ?: default
        else -> default
    }
    fun named(segments: List<String>, firstJoiner: String = " "): HeaderParts =
        if (segments.isEmpty()) HeaderParts(displayName) else HeaderParts(displayName, segments, firstJoiner)
    fun namedTokens(tokens: List<HeaderToken>): HeaderParts =
        if (tokens.isEmpty()) HeaderParts(displayName)
        else HeaderParts(displayName, tokens.map { it.text }, " ", tokens.map { it.kind })
    fun blank(value: String?): String? = value?.trim()?.takeIf { it.isNotEmpty() }
    fun relPath(value: String?): String? =
        blank(value)?.takeIf { it != "." }
    // Shared identity normalization: xd://resolve|reject (as name
    // or write path arg) dispatches as write/apply_patch here, so
    // direct callers get the same clean header build produces.
    val effectiveToolName = toolIdentity(toolName, args).canonicalName
    return when (effectiveToolName) {
        "edit", "apply_patch", "ast_edit" -> {
            // Multi-file ast_edit carries no inline segment: the
            // header count + stats live in the card header extra
            // (prototype `AstEdit: 2 modified`).
            val astEditFileCount = (args?.get("paths") as? JsonValue.Arr)?.items?.size
                ?: (args?.get("files") as? JsonValue.Arr)?.items?.size
            if (effectiveToolName == "ast_edit" && (astEditFileCount ?: 0) > 1) {
                HeaderParts(displayName)
            } else {
                val target = if (effectiveToolName == "ast_edit" && targetLine.isNotBlank()) targetLine else collapsedInput
                named(listOfNotNull(blank(target)))
            }
        }
        "write" -> {
            // No colon after the tool name: `Write <path>` /
            // `Write N files` (xd resolve/reject likewise) — the
            // header carries the file name(s); the body never
            // repeats the path again for a single write.
            val files = writeFiles.ifEmpty { writeFilesOf(args, null) }
            when {
                files.size > 1 -> HeaderParts(
                    displayName,
                    listOf("[doc] ${files.size}"),
                    " ",
                    listOf(HeaderTokenKind.Meta),
                )
                else -> {
                    val target = blank(collapsedInput) ?: files.firstOrNull()?.path?.let { blank(it) }
                    if (target != null) {
                        HeaderParts(displayName, listOf(target), " ", listOf(HeaderTokenKind.Value))
                    } else {
                        HeaderParts(displayName)
                    }
                }
            }
        }
        "read" -> {
            val files = readTargets.size.takeIf { it > 0 }
                ?: (args?.get("files") as? JsonValue.Arr)?.items?.size
                ?: (args?.get("paths") as? JsonValue.Arr)?.items?.size
            val count = files ?: if (collapsedInput.isNotBlank() || targetLine.isNotBlank()) 1 else 0
            when {
                count > 1 -> HeaderParts(displayName, listOf("[doc] $count"), " ", listOf(HeaderTokenKind.Meta))
                count == 1 -> {
                    val target = blank(readTargets.firstOrNull())
                        ?: blank(collapsedInput)
                        ?: blank(targetLine.substringBefore("; "))
                    namedTokens(
                        listOfNotNull(
                            target?.let { HeaderToken(it, HeaderTokenKind.Value) },
                        ),
                    )
                }
                else -> HeaderParts(displayName)
            }
        }
        "glob" -> {
            val count = splitVerbatimLines(outputText).count { it.isNotBlank() && it.trim() != "No files found matching pattern" }
            val limit = intArg("limit", 200).coerceIn(1, 200)
            val atLimit = count > 0 && count >= limit
            val pattern = blank(verbatimStringArg(args, "pattern")) ?: blank(collapsedInput)
            val path = relPath(verbatimStringArg(args, "path", "file_path", "file", "filename"))
            val target = when {
                path != null && pattern != null && pattern != "**/*" -> "$pattern in $path"
                path != null -> path
                pattern != null && pattern != "**/*" -> pattern
                else -> null
            }
            namedTokens(
                listOfNotNull(
                    target?.let { HeaderToken(it, HeaderTokenKind.Value) },
                    count.takeIf { it > 0 }?.let {
                        HeaderToken("$it${if (atLimit) "+" else ""}", HeaderTokenKind.Meta)
                    },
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
            val limit = intArg("limit", GREP_HEADER_LIMIT_CAP).coerceIn(1, GREP_HEADER_LIMIT_CAP)
            val limitReached = detailsRoot?.anyBoolFieldOf(
                "limitReached", "limit_reached", "outputTruncated", "output_truncated", "truncated",
            ) == true || (grepMatchCount > 0 && grepMatchCount >= limit)
            val effectiveCount = detailsRoot?.longFieldOf(
                "matches", "match_count", "matchCount", "totalMatches", "total_matches",
            )?.toInt()?.takeIf { it >= 0 } ?: grepMatchCount
            // Skipped count comes from engine details only; the old
            // trailer regex was fragile and is gone.
            val skipped = detailsRoot?.longFieldOf("skippedUnreadable", "skipped_unreadable")
                ?.toInt()?.takeIf { it > 0 }
            val showCount = effectiveCount > 0 || grepMatchCount > 0 ||
                outputText.contains("No matches found", ignoreCase = true)
            val countText = if (showCount) "$effectiveCount${if (limitReached) "+" else ""}" else null
            namedTokens(
                head.map { HeaderToken(it, HeaderTokenKind.Value) } + listOfNotNull(
                    countText?.let { HeaderToken(it, HeaderTokenKind.Meta) },
                    skipped?.let { HeaderToken(grepSkippedLabel(it), HeaderTokenKind.Meta) },
                ),
            )
        }
        "ast_grep" -> {
            val pattern = blank(verbatimStringArg(args, "pat", "pattern")) ?: blank(collapsedInput)
            val path = relPath(verbatimStringArg(args, "path", "file_path", "file", "filename"))
            val combined = when {
                pattern != null && path != null -> "$pattern in $path"
                else -> pattern ?: path
            }
            // Package 4 (owner): ast_grep thaws the frozen QA rule —
            // skip/limit details join slot3 as Meta tokens next to the
            // pattern-in-path Value token (mockup .out-warn source).
            val skipped = detailsRoot?.longFieldOf("skippedUnreadable", "skipped_unreadable")
                ?.toInt()?.takeIf { it > 0 }
            val limitReached = detailsRoot?.anyBoolFieldOf(
                "limitReached", "limit_reached", "outputTruncated", "output_truncated", "truncated",
            ) == true
            namedTokens(
                listOfNotNull(
                    combined?.let { HeaderToken(it, HeaderTokenKind.Value) },
                    skipped?.let { HeaderToken(grepSkippedLabel(it), HeaderTokenKind.Meta) },
                    if (limitReached) {
                        HeaderToken(grepSkippedLabel(0).substringBefore(" "), HeaderTokenKind.Meta)
                    } else {
                        null
                    },
                ),
            )
        }
        "bash", "shell" -> named(
            listOfNotNull(blank(collapsedInput)),
        )
        "eval" -> HeaderParts(displayName)
        "git" -> {
            // Package 4 (owner): slot3 stays empty; failure renders like
            // every other tool (red name/icon + settled duration from
            // the generic facts path), never a ✓/count/×1 segment here.
            val op = blank(verbatimStringArg(args, "op")) ?: blank(collapsedInput)
            namedTokens(
                listOfNotNull(
                    op?.let { HeaderToken(it, HeaderTokenKind.Value) },
                ),
            )
        }
        // Header shows only `Todo` + numeric progress (see
        // [todoHeaderProgress]); the current item lives in the body.
        "todo" -> HeaderParts(displayName)
        "think" -> HeaderParts(displayName)
        "web_search" -> {
            val failed = tool.isError || toolDetailsFailed(tool)
            val detailCount = detailsRoot
                ?.longFieldOf("count", "sourceCount", "source_count")
                ?.toInt()?.takeIf { it >= 0 }
                ?: detailsRoot?.arrayFieldOf("sources")?.size?.takeIf { it >= 0 }
            val sources = detailCount ?: webSearchSourceCount(outputText)
            val result = when {
                failed -> "×"
                detailCount != null -> detailCount.toString()
                outputText.isBlank() -> null
                else -> sources.toString()
            }
            namedTokens(
                listOfNotNull(
                    (blank(verbatimStringArg(args, "query")) ?: blank(collapsedInput))
                        ?.let { HeaderToken(it, HeaderTokenKind.Value) },
                    result?.let { HeaderToken(it, HeaderTokenKind.Meta) },
                ),
            )
        }
        "web_fetch" -> named(
            listOfNotNull(
                blank(verbatimStringArg(args, "url", "query")) ?: blank(collapsedInput),
            ),
        )
        else -> {
            val target = toolTargetSummary(effectiveToolName, args)
                ?: blank(verbatimStringArg(args, "path", "file_path", "file", "filename", "url", "query", "pattern", "pat", "command"))
                ?: blank(collapsedInput)?.takeIf { !it.contains(": ") }
            named(listOfNotNull(target))
        }
    }
}

/** Visual diff for an `ast_edit` card: the embedded `-N:text`/`+N:text`
 *  engine model lines from the output first (so
 *  [stripEmbeddedDiffLines] can dedupe them verbatim), else structured
 *  neither source carries a diff line. Only numbered embedded lines
 *  count, plus the standalone `…` hunk separator; a `Parse issues:`
 *  section's `- <error>` lines (and any other unnumbered `-/+` line)
 *  are diagnostics, never Removed/Added rows. */
internal fun astEditDiffLines(detailsJson: String, outputText: String): List<DiffLine>? =
    astEditDiffLines(parseToolJsonObject(detailsJson), outputText)

/** Root-taking overload for [astEditDiffLines] (parse-once). */
internal fun astEditDiffLines(detailsRoot: JsonValue.Obj?, outputText: String): List<DiffLine>? {
    val fromOutput = ArrayList<DiffLine>()
    var inParseIssues = false
    for (line in splitVerbatimLines(outputText)) {
        if (line.trim().startsWith("Parse issues:", ignoreCase = true)) {
            inParseIssues = true
            continue
        }
        if (inParseIssues) continue
        if (line == "…") {
            fromOutput += DiffLine(text = line, kind = DiffKind.Context, number = null)
            continue
        }
        if (line.firstOrNull() != '+' && line.firstOrNull() != '-') continue
        val parsed = embeddedDiffLine(line) ?: continue
        if (parsed.second == null) continue
        fromOutput += DiffLine(text = parsed.third, kind = parsed.first, number = parsed.second)
    }
    if (fromOutput.isNotEmpty()) return fromOutput
    val root = detailsRoot ?: return null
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

/** Cancelled-ask signal shared by both body containers (raw output and
 *  numbered answers): suppresses rendering on cancel error codes, an
 *  error output mentioning "cancelled", or a benign skip. Keeping one
 *  predicate prevents the raw container from hiding an error while the
 *  answers container parses the same error prose into fake answers. */
internal fun isAskBodyCancelled(tool: ToolRun): Boolean =
    tool.errorCode.equals("cancelled", true) ||
        tool.errorCode.equals("canceled", true) ||
        tool.errorCode.equals("aborted", true) ||
        tool.errorCode.equals("interrupted", true) ||
        (tool.isError && tool.output.contains("cancelled", ignoreCase = true)) ||
        tool.isBenignSkip()

/** One ask option as parsed from args (label + optional description). */
internal data class AskOptionView(val label: String, val description: String? = null)

/** One ask question as parsed from args, with its optional `hint`. */
internal data class AskQuestionView(
    val text: String,
    val hint: String? = null,
    val id: String? = null,
    val options: List<AskOptionView> = emptyList(),
)

/** Questions parsed from ask args (`questions[]`, else the single
 *  `question` arg / streamed partial preview). Each question carries
 *  its optional `hint` field (Q6) when the engine supplied one. */
internal fun askQuestionsOf(args: Map<String, JsonValue>?, tool: ToolRun): List<AskQuestionView> {
    fun str(obj: JsonValue.Obj, key: String): String? =
        (obj.entries[key] as? JsonValue.Str)?.value?.trim()?.takeIf { it.isNotEmpty() }
    val out = ArrayList<AskQuestionView>()
    for (item in (args?.get("questions") as? JsonValue.Arr)?.items.orEmpty()) {
        val obj = item as? JsonValue.Obj ?: continue
        val question = str(obj, "question") ?: continue
        val options = (obj.entries["options"] as? JsonValue.Arr)?.items.orEmpty().mapNotNull { option ->
            when (option) {
                is JsonValue.Str -> option.value.trim().takeIf { it.isNotEmpty() }
                    ?.let { AskOptionView(it) }
                is JsonValue.Obj -> str(option, "label")?.let { label ->
                    AskOptionView(label = label, description = str(option, "description"))
                }
                else -> null
            }
        }
        out += AskQuestionView(
            text = question,
            hint = str(obj, "hint"),
            id = str(obj, "id"),
            options = options,
        )
    }
    if (out.isEmpty()) {
        val single = verbatimStringArg(args, "question")
            ?: partialStringField(tool.args, "question")
            ?: partialStringField(tool.argsPreview, "question")
        single?.trim()?.takeIf { it.isNotEmpty() }?.let { out += AskQuestionView(text = it) }
    }
    return out
}

/** Scalar text of an ask answer-ish value (string/scalar), trimmed. */
private fun askScalarText(value: JsonValue?): String? = when (value) {
    is JsonValue.Str -> value.value.trim().takeIf { it.isNotEmpty() }
    is JsonValue.Scalar -> value.value.trim().takeIf { it.isNotEmpty() }
    else -> null
}

/** Structured `details.answers[]` in question order: paired with
 *  `details.questions[]` by `id` (unkeyed entries fill in order,
 *  answers with no matching question keep arrival order at the
 *  end); id-less shapes keep arrival order. Shared by
 *  [askAnswersOf] and [askCardText] so both pair identically. */
private fun structuredAskAnswersInOrder(root: JsonValue.Obj?): List<JsonValue> {
    val items = (root?.entries?.get("answers") as? JsonValue.Arr)?.items.orEmpty()
    if (items.isEmpty()) return emptyList()
    val byId = LinkedHashMap<String, JsonValue>()
    val unkeyed = ArrayList<JsonValue>()
    for (item in items) {
        val id = (item as? JsonValue.Obj)?.entries?.get("id")?.let { askScalarText(it) }
        if (id != null) byId[id] = item else unkeyed += item
    }
    if (byId.isEmpty()) return unkeyed
    val questionItems = (root?.entries?.get("questions") as? JsonValue.Arr)?.items.orEmpty()
    val ordered = ArrayList<JsonValue>()
    val knownIds = HashSet<String>()
    var unkeyedIndex = 0
    for (question in questionItems) {
        val questionId = (question as? JsonValue.Obj)?.entries?.get("id")?.let { askScalarText(it) }
        if (questionId != null) knownIds += questionId
        val answer = questionId?.let { byId[it] }
            ?: unkeyed.getOrNull(unkeyedIndex)?.also { unkeyedIndex++ }
            ?: continue
        ordered += answer
    }
    for ((id, answer) in byId) {
        if (id !in knownIds) ordered += answer
    }
    return ordered
}

/** Single read-only ask card text (prototype): per question — text,
 *  hint (quiet line under the question), options marked `✓`/`○`
 *  from the structured answer (neutral `-` while unanswered or on
 *  the raw-output fallback), the localized custom-answer line, and
 *  `→ <answer>` for free-text answers. Never renders the raw
 *  engine output (`User selected: …`), so answers appear exactly
 *  once. Cancelled asks render questions/hints only. */
internal fun askCardText(
    tool: ToolRun,
    questions: List<AskQuestionView>,
    detailsRoot: JsonValue.Obj?,
    customAnswerLabel: (String) -> String = { text -> "✓ Custom answer: $text" },
    outputText: String = tool.output,
): String {
    val cancelled = isAskBodyCancelled(tool)
    if (questions.isEmpty()) {
        if (cancelled) return ""
        return askAnswersOf(tool, customAnswerLabel, detailsRoot)
            .joinToString("\n").ifBlank { outputText }
    }
    val structured = if (cancelled) emptyList() else structuredAskAnswersInOrder(detailsRoot)
    val byId = HashMap<String, JsonValue>()
    for (answer in structured) {
        val id = (answer as? JsonValue.Obj)?.entries?.get("id")?.let { askScalarText(it) }
        if (id != null) byId[id] = answer
    }
    // Raw engine output renders in its own verbatim container; only
    // recognized engine answer prose (`User answers:` / `User selected:`
    // / custom-input lines) may also feed the read-only card. Arbitrary
    // raw output stays verbatim there and leaves the card neutral.
    val trimmedRawOutput = outputText.trimStart()
    val engineAnswerProse =
        trimmedRawOutput.startsWith("User answers:", ignoreCase = true) ||
            trimmedRawOutput.startsWith("User selected:", ignoreCase = true) ||
            trimmedRawOutput.startsWith("User provided custom input:", ignoreCase = true)
    val rawAnswers = if (!cancelled && structured.isEmpty() && (outputText.isBlank() || engineAnswerProse)) {
        askAnswersOf(tool, customAnswerLabel, detailsRoot)
    } else {
        emptyList()
    }
    val lines = ArrayList<String>()
    for ((index, question) in questions.withIndex()) {
        if (index > 0) lines += ""
        lines += question.text
        question.hint?.let { lines += it }
        val answer = if (cancelled) {
            null
        } else {
            question.id?.let { byId[it] } ?: structured.getOrNull(index)
        }
        val answerObj = answer as? JsonValue.Obj
        val selected = (answerObj?.entries?.get("selected_options") as? JsonValue.Arr)
            ?.items?.mapNotNull { askScalarText(it) }.orEmpty()
        val custom = answerObj?.let { askScalarText(it.entries["custom_input"]) }
        val legacy = when (answer) {
            is JsonValue.Obj -> listOf("answer", "text", "value")
                .firstNotNullOfOrNull { key -> askScalarText(answer.entries[key]) }
            else -> askScalarText(answer)
        }
        val rawAnswer = rawAnswers.getOrNull(index)
            ?.replace(ASK_ANSWER_NUMBERING_REGEX, "")?.trim()?.takeIf { it.isNotEmpty() }
        val hasStructuredAnswer = selected.isNotEmpty() || custom != null || legacy != null
        for (option in question.options) {
            val marker = when {
                !hasStructuredAnswer -> "-"
                option.label in selected || option.label == legacy -> "✓"
                else -> "○"
            }
            val description = option.description
            lines += if (description != null) {
                "$marker ${option.label}: $description"
            } else {
                "$marker ${option.label}"
            }
        }
        if (!cancelled) {
            selected.filter { picked -> question.options.none { it.label == picked } }
                .forEach { lines += "✓ $it" }
            if (custom != null) lines += customAnswerLabel(custom)
            if (legacy != null && question.options.none { it.label == legacy }) {
                lines += "→ $legacy"
            }
            if (rawAnswer != null) lines += "→ $rawAnswer"
        }
    }
    return lines.joinToString("\n")
}

/** Numbered ask answers for the expanded second output container.
 *  Primary source is the backend details shape: `details.answers[]`
 *  objects `{id, selected_options[], custom_input?}` paired with
 *  `details.questions[]` by `id` (question order; unanswered
 *  questions drop). Answer text mirrors the engine formatter: ready
 *  options (`selected_options` joined with `, `) first, then a custom
 *  answer rendered via [customAnswerLabel] (`✓ Custom answer: …`
 *  by default) on its own following line when both exist, or as the
 *  whole answer when only the custom input exists (D-UI-10). Id-less
 *  answer entries pair by index with questions; plain string entries
 *  fall back to verbatim lines. Only when no structured details
 *  answers exist does the raw output fallback run (`User answers:`
 *  label and any pre-existing `1.` numbering stripped, so answers
 *  are never duplicated or double-numbered).
 *  Cancelled asks answer nothing. Formatted via [formatAskAnswers]. */
internal fun askAnswersOf(
    tool: ToolRun,
    customAnswerLabel: (String) -> String = { text -> "✓ Custom answer: $text" },
): List<String> = askAnswersOf(tool, customAnswerLabel, parseToolJsonObject(tool.detailsJson))

/** Root-taking overload for [askAnswersOf] (parse-once). */
internal fun askAnswersOf(
    tool: ToolRun,
    customAnswerLabel: (String) -> String,
    detailsRoot: JsonValue.Obj?,
): List<String> {
    if (isAskBodyCancelled(tool)) return emptyList()
    fun scalarText(value: JsonValue?): String? = askScalarText(value)
    fun structuredAnswerText(answer: JsonValue.Obj): String? {
        val custom = scalarText(answer.entries["custom_input"])
        val selected = (answer.entries["selected_options"] as? JsonValue.Arr)?.items
            ?.mapNotNull { scalarText(it) }.orEmpty()
        if (selected.isNotEmpty()) {
            val ready = selected.joinToString(", ")
            return if (custom != null) "$ready\n${customAnswerLabel(custom)}" else ready
        }
        if (custom != null) return customAnswerLabel(custom)
        // Legacy/generic shapes kept as a last structured resort.
        return listOf("answer", "text", "value")
            .firstNotNullOfOrNull { key -> scalarText(answer.entries[key]) }
    }
    val root = detailsRoot
    val structuredAnswers = structuredAskAnswersInOrder(root)
    if (structuredAnswers.isNotEmpty()) {
        val structured = structuredAnswers.mapNotNull { answer ->
            val text = when (answer) {
                is JsonValue.Obj -> structuredAnswerText(answer)
                else -> scalarText(answer)
            }
            text?.takeIf { it.isNotBlank() }
        }
        if (structured.isNotEmpty()) return formatAskAnswers(structured)
    }
    scalarText(root?.entries?.get("answer"))?.let { return formatAskAnswers(listOf(it)) }
    // Raw freeform fallback: strip the label line and any existing
    // `1.`/`1)` numbering so formatAskAnswers never double-numbers.
    // Engine single/multi format (`User selected: a, b` plus an
    // optional `User provided custom input: …` line) is normalized
    // to bare answer text / the localized custom label, so the
    // English leak never reaches the numbered answers either.
    fun stripEnginePrefix(line: String): String {
        val trimmed = line.trim()
        val selectedPrefix = "User selected:"
        val customPrefix = "User provided custom input:"
        return when {
            trimmed.startsWith(selectedPrefix, ignoreCase = true) ->
                trimmed.substring(selectedPrefix.length).trim()
            trimmed.startsWith(customPrefix, ignoreCase = true) ->
                customAnswerLabel(trimmed.substring(customPrefix.length).trim())
            else -> trimmed
        }
    }
    val rawLines = splitVerbatimLines(tool.output.trim())
        .dropWhile { it.isBlank() }
    val bodyLines = if (rawLines.firstOrNull()?.trim()?.startsWith("User answers:", ignoreCase = true) == true) {
        rawLines.drop(1).dropWhile { it.isBlank() }
    } else {
        rawLines
    }
    // A `User provided custom input:` line belongs to the preceding
    // selected-answers line (one answer, two lines).
    val normalizedLines = ArrayList<String>()
    for (line in bodyLines) {
        val trimmed = line.trim()
        val customPrefix = "User provided custom input:"
        if (trimmed.startsWith(customPrefix, ignoreCase = true) &&
            normalizedLines.isNotEmpty() && normalizedLines.last().isNotBlank()
        ) {
            normalizedLines[normalizedLines.lastIndex] =
                normalizedLines.last() + "\n" + stripEnginePrefix(line)
        } else {
            normalizedLines += line
        }
    }
    val paragraphs = ArrayList<String>()
    val current = StringBuilder()
    fun flush() {
        if (current.isNotBlank()) paragraphs += current.toString().trim()
        current.clear()
    }
    for (line in normalizedLines) {
        if (line.isBlank()) flush() else {
            if (current.isNotEmpty()) current.append('\n')
            current.append(stripEnginePrefix(line).replace(ASK_ANSWER_NUMBERING_REGEX, ""))
        }
    }
    flush()
    val answers = if (paragraphs.size > 1) {
        paragraphs
    } else {
        normalizedLines.map { stripEnginePrefix(it).replace(ASK_ANSWER_NUMBERING_REGEX, "") }
    }
    return formatAskAnswers(answers)
}

/** Collapsed one-line container text for a tool card (rendered with
 *  `softWrap=false`, `overflow=Clip` — no ellipsis): the first
 *  logical line of [ToolPresentation.fullCommand] verbatim for
 *  command tools (bash/shell/eval), else [ToolPresentation.collapsedInput]
 *  (ask: first question; grep/glob/ast_grep/web_search: target line;
 *  write/generic: path/target). Read/edit/todo render no generic
 *  input container (their path/progress rows are header-adjacent
 *  slots built by the card), so callers gate those out. */
internal fun collapsedContainerText(toolName: String, presentation: ToolPresentation): String {
    if (presentation.fullCommand.isNotBlank() &&
        ToolRendererRegistry.specFor(toolName).commandMode != ToolCommandMode.None
    ) {
        return firstLogicalLine(presentation.fullCommand)
    }
    return presentation.collapsedInput
}

/** Expanded input-container text (full width, wraps, vertical scroll
 *  within the block max height): full command verbatim for command
 *  tools; the payload ([ToolPresentation.argsText]) for write/think/
 *  eval-style tools when present; else the full target line (fallback
 *  collapsed input). Facts stay in the header row, never duplicated
 *  here. `grep`/`ast_grep` return their full target line so the expanded
 *  Input wraps at full width instead of re-showing the ellipsized
 *  collapsed preview (norm §1.1). */
internal fun expandedInputText(toolName: String, presentation: ToolPresentation): String {
    if (ToolRendererRegistry.specFor(toolName).commandMode != ToolCommandMode.None &&
        presentation.fullCommand.isNotBlank()
    ) {
        return presentation.fullCommand
    }
    if (presentation.argsText.isNotBlank()) return presentation.argsText
    return presentation.targetLine.ifBlank { presentation.collapsedInput }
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
private fun detailsStringField(detailsJson: String, vararg keys: String): String? =
    detailsStringField(parseToolJsonObject(detailsJson), *keys)

/** Root-taking overload for [detailsStringField] (parse-once). */
private fun detailsStringField(root: JsonValue.Obj?, vararg keys: String): String? {
    if (root == null) return null
    for (key in keys) {
        val value = (root.entries[key] as? JsonValue.Str)?.value?.trim()
        if (!value.isNullOrEmpty()) return value
    }
    return null
}

/** Engine `details.diff`: numbered lines `-12|old` / `+13|new` / ` 12|ctx`
 *  (contract S1+S2). Null when absent/blank/unparseable. */
internal fun detailsDiffLines(detailsJson: String): List<DiffLine>? =
    detailsDiffLines(parseToolJsonObject(detailsJson))

/** Root-taking overload for [detailsDiffLines] (parse-once). */
internal fun detailsDiffLines(root: JsonValue.Obj?): List<DiffLine>? {
    if (root == null) return null
    val diff = (root.entries["diff"] as? JsonValue.Str)?.value ?: return null
    if (diff.isBlank()) return null
    val allLines = splitVerbatimLines(diff)
    // Unified-diff file headers (`--- a/x`, `+++ b/x`, or bare-path
    // `--- x`/`+++ x`) are stripped when the next non-header line starts
    // a hunk (`@@`) or is a numbered diff row (`[+- ]N|...`): the old
    // aggregate shape carries no `@@` line, so numbered rows mark the
    // hunk start there. A content line that merely starts with `--- `/
    // `+++ ` mid-hunk is real removed/added text and survives, since the
    // next line is plain content (neither `@@` nor a numbered row).
    fun isFileHeader(line: String): Boolean {
        val trimmed = line.trimEnd()
        return trimmed == "---" || trimmed == "+++" || trimmed.startsWith("--- ") || trimmed.startsWith("+++ ")
    }
    fun isNumberedDiffRow(line: String): Boolean =
        NUMBERED_DIFF_ROW_REGEX.containsMatchIn(line)
    fun startsHunk(line: String?): Boolean =
        line != null && (line.startsWith("@@") || isNumberedDiffRow(line))
    fun isBarePathHeader(index: Int, line: String): Boolean {
        val first = line.firstOrNull()
        val prev = allLines.getOrNull(index - 1)
        val next = allLines.getOrNull(index + 1)
        // A bare `<path>` line from apply_patch's aggregate diff opens a
        // file section (start of diff or after a blank separator) and is
        // immediately followed by that file's first hunk/numbered row.
        val notBlankStart = line.isNotBlank() && !line.startsWith("@@") && line != "…"
        val notDiffPrefixed = first != '+' && first != '-' && first != ' '
        val atStartOrAfterBlank = index == 0 || prev.isNullOrBlank()
        val afterFileHeader = prev != null && isFileHeader(prev)
        val sectionStart = atStartOrAfterBlank || afterFileHeader
        val followedByHunk = startsHunk(next)
        val followedByHeader = next != null && isFileHeader(next)
        val headerOk = notBlankStart && notDiffPrefixed
        val positioned = sectionStart && (followedByHunk || followedByHeader)
        return headerOk && positioned
    }
    val rawLines = allLines.filterIndexed { index, line ->
        when {
            // Leading file headers are unconditional: the card path row
            // already names the file (apply_patch aggregate diff leads
            // with a bare `<path>` line; unified diffs lead `---`/`+++`).
            isFileHeader(line) -> {
                val onlyHeadersBefore = (0 until index).all { i ->
                    val prior = allLines[i]
                    isFileHeader(prior) || isBarePathHeader(i, prior) || prior.isBlank()
                }
                if (onlyHeadersBefore) {
                    false
                } else {
                    // Only the immediate next line or a directly following header
                    // pair can be a file header; scanning an unbounded run would
                    // swallow a mid-hunk content line that starts with `--- `
                    // right before the next file's actual header pair.
                    val next = allLines.getOrNull(index + 1)
                    val next2 = allLines.getOrNull(index + 2)
                    val stripped = startsHunk(next) || (next != null && isFileHeader(next) && startsHunk(next2))
                    !stripped
                }
            }
            else -> true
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
        "eval" -> (
            verbatimStringArg(args, "language")?.trim()?.takeIf { it.isNotEmpty() }
                ?: partialStringField(tool.args, "language")?.trim()?.takeIf { it.isNotEmpty() }
                ?: partialStringField(tool.argsPreview, "language")?.trim()?.takeIf { it.isNotEmpty() }
            )?.takeIf { !isDefaultEvalLanguage(it) }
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
        "git" -> verbatimStringArg(args, "op")
            ?: partialStringField(tool.args, "op")
            ?: partialStringField(tool.argsPreview, "op")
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
private val TODO_TRAILING_STATUS_REGEX =
    Regex("""\s*\[(completed|in_progress|pending|blocked)\]\s*(\([^)]*\))?\s*$""")
private val TODO_TRAILING_PAREN_REGEX =
    Regex("""\s*\((in progress|pending|blocked[^)]*|dropped)\)\s*$""")
private val TODO_BLOCKED_PAREN_NOTE_REGEX = Regex("""\s*\(blocked:\s*([^)]+)\)\s*$""")
private val TODO_BLOCKED_BRACKET_NOTE_REGEX = Regex("""\s*\[blocked\]\s*\(([^)]+)\)\s*$""")
private val TODO_STATUS_TAG_REGEX = Regex("""\s*\[(completed|in_progress|pending|blocked)\]""")
private val ROMAN_ITEM_PREFIX_REGEX = Regex("""^[IVXLCDM]+\.\s""")
private val GREP_INLINE_SKIPPED_REGEX = Regex("""\s*\(\d+ file\(s\) skipped: unreadable\)""")
private val TODO_REMAINING_ITEMS_HEADER_REGEX = Regex("""^\s*Remaining items(\s*\(\d+\))?\s*:.*$""")
private val ASK_ANSWER_NUMBERING_REGEX = Regex("""^\s*\d+[.)]\s*""")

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

/** Todo counts: [active] mirrors [inProgress] only (blocked is NOT
 *  active), [done] = completed + abandoned + skipped,
 *  [inProgress] = current in-progress tasks, [blocked] = blocked
 *  tasks (exposed separately for the header and the body counter),
 *  [upcoming] = pending (and, for now, any future `failed` status),
 *  [total] = every counted task. Future split: `skipped` already
 *  folds into [done]; a dedicated `failed` field is future work. */
@Immutable
internal data class TodoCounts(
    val active: Int,
    val upcoming: Int,
    val done: Int,
    val inProgress: Int = 0,
    val blocked: Int = 0,
    val total: Int = 0,
)

/** Header progress `done/total` (done = completed + abandoned/skipped
 *  + just-completed; in-progress and blocked count only in the
 *  denominator, matching the status-row counter). Null when nothing
 *  is countable. Pure (unit-tested). */
internal fun todoHeaderProgress(counts: TodoCounts?): String? {
    val total = counts?.total ?: 0
    if (counts == null || total <= 0) return null
    return "${counts.done}/$total"
}

/** Blocked header segment (`N blocked`), only when blocked > 0. */
internal fun todoBlockedLabel(counts: TodoCounts?): String? =
    counts?.blocked?.takeIf { it > 0 }?.let { "$it blocked" }

/** [TodoCounts] for the todo body counter line: `details.phases`
 *  statuses when countable, else body-line states via [todoLineState]
 *  over ONE source only — the `Remaining items` summary section rows
 *  are ignored (they duplicate the phase rows below). Blocked rows
 *  split out of in-progress via [todoIconStatus] in the body path.
 *  Null when nothing is countable. */
internal fun todoCountsOf(
    detailsJson: String,
    bodyText: String,
    beforeDoneTitles: Set<String>,
): TodoCounts? = todoCountsOf(parseToolJsonObject(detailsJson), bodyText, beforeDoneTitles)

/** Root-taking overload for [todoCountsOf] (parse-once). */
internal fun todoCountsOf(
    root: JsonValue.Obj?,
    bodyText: String,
    beforeDoneTitles: Set<String>,
): TodoCounts? {
    if (root != null) {
        val phases = (root.entries["phases"] as? JsonValue.Arr)?.items
        if (phases != null) {
            var inProgress = 0
            var blocked = 0
            var upcoming = 0
            var done = 0
            var total = 0
            for (phaseValue in phases) {
                val phase = phaseValue as? JsonValue.Obj ?: continue
                val tasks = (phase.entries["tasks"] as? JsonValue.Arr)?.items.orEmpty()
                for (taskValue in tasks) {
                    val task = taskValue as? JsonValue.Obj ?: continue
                    (task.entries["content"] as? JsonValue.Str)?.value?.takeIf { it.isNotBlank() } ?: continue
                    total++
                    when ((task.entries["status"] as? JsonValue.Str)?.value) {
                        "completed", "abandoned", "skipped" -> done++
                        "in_progress" -> inProgress++
                        "blocked" -> blocked++
                        else -> upcoming++
                    }
                }
            }
            if (total > 0) {
                return TodoCounts(
                    active = inProgress,
                    upcoming = upcoming,
                    done = done,
                    inProgress = inProgress,
                    blocked = blocked,
                    total = total,
                )
            }
        }
    }
    var inProgress = 0
    var blocked = 0
    var upcoming = 0
    var done = 0
    var total = 0
    for (line in splitVerbatimLines(withoutTodoRemainingItemsSection(bodyText))) {
        val state = todoLineState(line, beforeDoneTitles)
        when (state) {
            TodoLineState.InProgress -> {
                total++
                if (todoIconStatus(line, state) == "blocked") blocked++ else inProgress++
            }
            TodoLineState.Pending -> { upcoming++; total++ }
            TodoLineState.DoneBefore, TodoLineState.DoneJustNow -> { done++; total++ }
            TodoLineState.Normal -> Unit
        }
    }
    return if (total > 0) {
        TodoCounts(
            active = inProgress,
            upcoming = upcoming,
            done = done,
            inProgress = inProgress,
            blocked = blocked,
            total = total,
        )
    } else {
        null
    }
}

/** Todo body line with tree glyphs (`├─`/`└─`), a leading checkbox
 *  (`[ ]`/`[x]`), a leading state glyph and any textual status
 *  marker (`[in_progress]`, `(in progress)`, …) removed: the body
 *  renders [TodoStatusIcon] per row (icons only), so status words
 *  would duplicate it. A blocked note survives as `— <note>`.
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
    if (first != null && first in glyphs) text = text.drop(1).trimStart()
    TODO_BLOCKED_BRACKET_NOTE_REGEX.replace(text) { " — ${it.groupValues[1].trim()}" }.let { text = it }
    TODO_BLOCKED_PAREN_NOTE_REGEX.replace(text) { " — ${it.groupValues[1].trim()}" }.let { text = it }
    text = text.replace(TODO_TRAILING_STATUS_REGEX, "")
    text = text.replace(TODO_TRAILING_PAREN_REGEX, "")
    return text.replace(TODO_STATUS_TAG_REGEX, "").trim()
}

/** [todoDisplayLine] with a leading workspace root stripped (boundary
 *  only, via [withoutWorkspaceRoot]); blank results render as a space. */
internal fun todoDisplayText(line: String, workspaceRoot: String): String =
    todoDisplayLine(line).withoutWorkspaceRoot(workspaceRoot).ifEmpty { " " }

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
private fun todoJustCompletedTitles(
    tool: ToolRun,
    args: Map<String, JsonValue>?,
    detailsRoot: JsonValue.Obj?,
): Set<String> {
    val titles = HashSet<String>()
    var hasCompletedTasks = false
    var hasPhases = false
    if (detailsRoot != null) {
        val root = detailsRoot
        hasPhases = root.entries["phases"] is JsonValue.Arr
        val completedTasks = root.entries["completedTasks"] as? JsonValue.Arr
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
): Set<String> = computeTodoBeforeDoneTitles(
    tool, args, bodyText, parseToolJsonObject(tool.detailsJson),
)

/** Root-taking overload for [computeTodoBeforeDoneTitles]
 *  (parse-once). */
internal fun computeTodoBeforeDoneTitles(
    tool: ToolRun,
    args: Map<String, JsonValue>?,
    bodyText: String,
    detailsRoot: JsonValue.Obj?,
): Set<String> {
    val justNow = todoJustCompletedTitles(tool, args, detailsRoot)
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
private fun todoExpandedText(
    root: JsonValue.Obj?,
    args: Map<String, JsonValue>?,
    rawArgs: String,
): String? {
    if (root == null) return structuredTodoText(root)
    val phaseValues = (root.entries["phases"] as? JsonValue.Arr)?.items ?: return structuredTodoText(root)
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
        "ast_grep" -> {
            val pattern = verbatimStringArg(args, "pat", "pattern") ?: return null
            val path = verbatimStringArg(args, "path")?.takeIf { it.isNotBlank() }
            if (path == null) pattern else "$pattern in $path"
        }
        "web_search" -> verbatimStringArg(args, "query")
        "ask" -> ((args["questions"] as? JsonValue.Arr)?.items?.firstOrNull() as? JsonValue.Obj)
            ?.entries?.get("question")?.let { it as? JsonValue.Str }?.value?.takeIf { it.isNotBlank() }
        else -> null
    }
}

/** Aggregate header progress `done/total` across `details.phases`
 *  tasks (done = completed/abandoned/skipped; in-progress and blocked
 *  in the denominator only — same formula as [todoHeaderProgress],
 *  so the header and the status row agree); null when nothing
 *  countable. */
private fun todoProgressLabel(root: JsonValue.Obj?): String? =
    todoHeaderProgress(todoCountsOf(root, bodyText = "", beforeDoneTitles = emptySet()))

/** Structured todo lines from `details.phases` (phase headers +
 *  status glyphs; progress counters omitted, see
 *  [withoutTodoProgressOnlyLines]), or null when details are
 *  absent/unparseable (caller falls back to the raw output text). */
private fun structuredTodoText(root: JsonValue.Obj?): String? {
    if (root == null) return null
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
fun isContextToolName(name: String): Boolean = ToolRendererRegistry.isContextTool(name)

val CONTEXT_TOOL_NAMES: Set<String> = ToolRendererRegistry.contextToolNames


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
        // Input preview is the pattern (like other tools), not the
        // target filename; paths are only a fallback when no
        // pattern arg is present.
        val pattern = verbatimStringArg(args, "pat", "pattern", "query")
            ?.trim()?.takeIf { it.isNotEmpty() }
        if (pattern != null) return pattern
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
    return collapsedInput
}

/** Compact header facts (icons/numbers/minimum text only — no verbose
 *  words like `pattern`/`limit`), scalar metadata only,
 *  present-and-non-default only (defaults pinned to the engine
 *  schema: bash timeout 300, eval timeout 30, web_search limit 10,
 *  grep/glob gitignore true, grep case true, read offset /
 *  grep context+skip / ast_grep skip 0). Token forms: timeout =
 *  `⏱ Ns`; flags = bare key (`pty`, `async`, `reset`) or short
 *  glyph (`aa` case-insensitive, `!gi` gitignore off, `≣`
 *  multiline); numbers = `skip N` / `ctx N` / `lim N`; web_search
 *  recency = `⏱ d|w|m|y|h` short value. Whitelist per tool;
 *  edit-family, write, think and ask carry none (diff stats / path /
 *  payload / first question already declare it). Todo keeps
 *  `op` + header progress for grouped-child labels. Default/custom
 *  tools fall back to bare generic values (header-declared keys
 *  dropped). Unparseable args are silently empty — never raw JSON. */
private fun factsPresentation(
    toolName: String,
    args: Map<String, JsonValue>?,
    collapsedInput: String,
    detailsRoot: JsonValue.Obj?,
): List<String> {
    // Todo header facts: bare op (except the default `init`) plus the
    // aggregate `done/total` progress from details — present even when
    // args are unparseable, since the collapsed input carries nothing.
    if (toolName == "todo" || args.isNullOrEmpty()) {
        return if (toolName == "todo") {
            val op = when (val value = args?.get("op")) {
                is JsonValue.Str -> value.value
                is JsonValue.Scalar -> value.value
                else -> null
            }?.trim()?.takeIf { it.isNotEmpty() && !it.equals("init", ignoreCase = true) }
            listOfNotNull(op, todoProgressLabel(detailsRoot))
        } else {
            emptyList()
        }
    }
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
        "grep" -> listOfNotNull(
            factIf("case") { it == "false" }?.let { "aa" },
            factIf("gitignore") { it == "false" }?.let { "!gi" },
            scalarText("skip")?.trim()?.takeIf { it.isNotEmpty() && it != "0" }?.let { "skip $it" },
            scalarText("context")?.trim()?.takeIf { it.isNotEmpty() && it != "0" }?.let { "ctx $it" },
            factIf("multiline") { it == "true" }?.let { "≣" },
        )
        "glob" -> listOfNotNull(
            factIf("gitignore") { it == "false" }?.let { "!gi" },
        )
        "ast_grep" -> listOfNotNull(
            scalarText("skip")?.trim()?.takeIf { it.isNotEmpty() && it != "0" }?.let { "skip $it" },
        )
        // cwd moves to the dim `cd <dir> &&` header prefix (commandCwd).
        "bash", "shell" -> listOfNotNull(
            factIf("pty") { it == "true" },
            factIf("async") { it == "true" },
        )
        "eval" -> listOfNotNull(
            scalarText("language")?.trim()?.takeIf { it.isNotEmpty() && !isDefaultEvalLanguage(it) },
            factIf("reset") { it == "true" }?.let { "↺" },
        )
        "web_search" -> listOfNotNull(
            scalarText("recency")?.trim()?.takeIf { it.isNotEmpty() }?.let { raw ->
                val short = when (raw.lowercase()) {
                    "hour", "hours", "h" -> "h"
                    "day", "days", "d" -> "d"
                    "week", "weeks", "w" -> "w"
                    "month", "months", "m" -> "m"
                    "year", "years", "y" -> "y"
                    else -> raw.lowercase().take(3)
                }
                "⏱ $short"
            },
        )
        "git" -> listOfNotNull(
            scalarText("rev")?.trim()?.takeIf { it.isNotEmpty() },
            scalarText("path")?.trim()?.takeIf { it.isNotEmpty() },
        )
        // Ask carries no N/multi facts; the first question is the
        // collapsed facts container itself.
        "ask" -> emptyList()
        "edit", "apply_patch", "ast_edit", "write", "think" -> emptyList()
        else -> {
            val declared = headerDeclaredArgKeys(toolName, args, collapsedInput)
            args.entries
                .filter { it.key !in declared && it.key != "hidden" && it.key !in setOf("name", "title", "task", "intent") }
                .mapNotNull { (_, value) -> inlineValue(value).takeIf { it.isNotBlank() } }
        }
    }
}

/** First present entry among [keys] (camel/snake aliases tried in
 *  order) — the single normalization point for details shapes. */
private fun JsonValue.Obj.fieldOf(vararg keys: String): JsonValue? =
    keys.firstNotNullOfOrNull { entries[it] }

private fun JsonValue.Obj.stringFieldOf(vararg keys: String): String? =
    (fieldOf(*keys) as? JsonValue.Str)?.value

private fun JsonValue.Obj.boolFieldOf(vararg keys: String): Boolean? = when (val value = fieldOf(*keys)) {
    is JsonValue.Scalar -> value.value.trim().lowercase().toBooleanStrictOrNull()
    is JsonValue.Str -> value.value.trim().lowercase().toBooleanStrictOrNull()
    else -> null
}

/** True when any present alias is true (first-present doesn't mask later true aliases). */
private fun JsonValue.Obj.anyBoolFieldOf(vararg keys: String): Boolean =
    keys.any { boolFieldOf(it) == true }

private fun JsonValue.Obj.longFieldOf(vararg keys: String): Long? = when (val value = fieldOf(*keys)) {
    is JsonValue.Scalar -> value.value.trim().toDoubleOrNull()?.toLong()
    is JsonValue.Str -> value.value.trim().toDoubleOrNull()?.toLong()
    else -> null
}

private fun JsonValue.Obj.arrayFieldOf(vararg keys: String): List<JsonValue>? =
    (fieldOf(*keys) as? JsonValue.Arr)?.items

/** Localized wording for the compact [detailsFactsOf] header facts.
 *  Parameterized facts are lambdas over their numeric value
 *  ([failedAt] receives the 1-based index); the rest are plain
 *  strings. [Default] is the English wording the facts shipped
 *  with (`exit N`, `⏱ Ns`, `1 note`/`N notes`, …). */
internal data class DetailsFactsLabels(
    val exit: (Long) -> String = { code -> "exit $code" },
    val timedOut: String = "timed out",
    val cancelled: String = "cancelled",
    val timeoutOff: String = "⏱ off",
    val timeoutSeconds: (Long) -> String = { seconds -> "⏱ ${seconds}s" },
    val requestedSeconds: (Long) -> String = { seconds -> "req ${seconds}s" },
    val persistent: String = "persistent",
    val notes: (Int) -> String = { count -> if (count == 1) "1 note" else "$count notes" },
    val failedAt: (Long) -> String = { index -> "failed @$index" },
    val appliedCount: (Long) -> String = { count -> "applied $count" },
    val failedCount: (Long) -> String = { count -> "failed $count" },
    val parseErrors: (Long) -> String =
        { count -> if (count == 1L) "1 parse error" else "$count parse errors" },
    val replacements: (Long) -> String =
        { count -> if (count == 1L) "1 replacement" else "$count replacements" },
) {
    companion object {
        val Default: DetailsFactsLabels = DetailsFactsLabels()
    }
}

/** [DetailsFactsLabels] from the current locale's string/plural
 *  resources (see `tool_details_*` in values/strings.xml). Rebuilt
 *  when the resources/configuration change so a locale switch never
 *  serves stale facts. */
@Composable
internal fun rememberDetailsFactsLabels(): DetailsFactsLabels {
    val resources = LocalContext.current.resources
    val configuration = LocalConfiguration.current
    return remember(resources, configuration) {
        DetailsFactsLabels(
            exit = { code -> resources.getString(R.string.tool_details_exit, code) },
            timedOut = resources.getString(R.string.tool_details_timed_out),
            cancelled = resources.getString(R.string.tool_details_cancelled),
            timeoutOff = resources.getString(R.string.tool_details_timeout_off),
            timeoutSeconds = { seconds -> resources.getString(R.string.tool_details_timeout_seconds, seconds) },
            requestedSeconds = { seconds -> resources.getString(R.string.tool_details_requested_seconds, seconds) },
            persistent = resources.getString(R.string.tool_details_persistent),
            notes = { count -> resources.getQuantityString(R.plurals.tool_details_notes, count, count) },
            failedAt = { index -> resources.getString(R.string.tool_details_failed_at, index) },
            appliedCount = { count -> resources.getString(R.string.tool_details_applied_count, count) },
            failedCount = { count -> resources.getString(R.string.tool_details_failed_count, count) },
            parseErrors = { count ->
                resources.getQuantityString(R.plurals.tool_details_parse_errors, count.toInt(), count.toInt())
            },
            replacements = { count ->
                resources.getQuantityString(R.plurals.tool_details_replacements, count.toInt(), count.toInt())
            },
        )
    }
}

/**
 * Details-derived failure for shell/eval tools: the same engine
 * details fields [detailsFactsOf] projects as header facts
 * (nonzero `exitCode`/`exit_code`, true `timedOut`/`timed_out`,
 * true `cancelled`/`canceled`) also mark the tool failed even
 * when `isError` is false, so failed styling (red title/rail,
 * error body) and [toolStatusKind] do not depend on the error
 * flag alone. Gated to bash/shell/eval exactly like the facts —
 * in particular a cancelled `ask` never gains a details failure
 * here, and [ToolRun.isBenignSkip] semantics stay untouched.
 * Cheap pre-check: details carrying none of the failure keys
 * return false without a JSON parse.
 */
internal fun detailsFailureOf(toolName: String, detailsJson: String): Boolean {
    val segment = toolIdentity(toolName).normalizedName
    if (segment != "bash" && segment != "shell" && segment != "eval") return false
    if (detailsJson.isBlank()) return false
    if (!detailsJson.contains("exitCode") && !detailsJson.contains("exit_code") &&
        !detailsJson.contains("timedOut") && !detailsJson.contains("timed_out") &&
        !detailsJson.contains("cancelled") && !detailsJson.contains("canceled")
    ) {
        return false
    }
    return detailsFailureOf(toolName, parseToolJsonObject(detailsJson))
}

/** Root-taking overload for [detailsFailureOf] (parse-once). */
internal fun detailsFailureOf(toolName: String, root: JsonValue.Obj?): Boolean {
    val segment = toolIdentity(toolName).normalizedName
    if (segment != "bash" && segment != "shell" && segment != "eval") return false
    if (root == null) return false
    val code = root.longFieldOf("exitCode", "exit_code")
    if (code != null && code != 0L) return true
    if (root.boolFieldOf("timedOut", "timed_out") == true) return true
    if (root.boolFieldOf("cancelled", "canceled") == true) return true
    return false
}

/** [detailsFailureOf] for a whole [ToolRun]. */
internal fun toolDetailsFailed(tool: ToolRun): Boolean =
    detailsFailureOf(tool.name, tool.detailsJson)

/** Duration facts emitted by [formatDuration] (`131ms`, `1.2s`, `2m3s`). */
internal fun isDurationFact(fact: String): Boolean =
    Regex("""^\d+(\.\d+)?(ms|s|m\d*s?|h\d*m?|d\d*h?)$""").matches(fact)

private fun toolDurationFallbackFact(
    toolName: String,
    durationMs: Long?,
    existingFacts: List<String>,
): String? {
    val duration = durationMs?.takeIf { it > 0L } ?: return null
    val shown = formatDuration(duration)
    return when {
        existingFacts.any { it == shown || isDurationFact(it) } -> null
        toolName == "bash" || toolName == "shell" -> shown
        toolName == "eval" && duration > EVAL_DURATION_FACT_MIN_MS -> shown
        else -> null
    }
}

/**
 * Compact header facts projected from engine `details` only, via
 * [parseToolJsonObject] (camel/snake normalized once in the helpers
 * above). All wording comes from [labels]
 * ([DetailsFactsLabels.Default] unless a localized set is passed);
 * the forms in parentheses below are the Default renderings.
 * Present-and-non-default fields only; absent fields render
 * nothing — never parsed from output text, never invented:
 * - bash/shell: nonzero `exitCode`/`exit_code` (`exit N`), true
 *   `timedOut`/`timed_out` (`timed out`), true `cancelled`
 *   (`cancelled`), and `wallTimeMs`/`wall_time_ms`/`durationMs`/
 *   `duration_ms` as a compact duration. Timeout fields are
 *   intentionally hidden from the slot (§6).
 * - eval: wall duration above 200ms only (`formatDuration`).
 * - edit (batch): `failedIndex`/`failed_index` (`failed @N`,
 *   1-based).
 * - apply_patch / resolve / write: nonempty `failed` array
 *   (`failed N`).
 * Service-bookkeeping fields (applied counts, replacement
 *   counts, note counts, parse-error counts) are never facts:
 *   counts live in header meta only.
 * Every other tool, or unparseable/absent details: empty.
 */
internal fun detailsFactsOf(
    toolName: String,
    detailsJson: String,
    labels: DetailsFactsLabels = DetailsFactsLabels.Default,
    args: Map<String, JsonValue>? = null,
): List<String> = detailsFactsOf(toolName, parseToolJsonObject(detailsJson), labels, args)

/** Unified warnings projection from engine `details` (owner plan):
 *  numeric fields stay numeric logic here; textual notes/warnings/
 *  parseErrors become footer lines. Unknown tools -> empty. */
@Suppress("LongMethod", "CyclomaticComplexMethod")
internal fun buildToolWarnings(toolName: String, root: JsonValue.Obj?): ToolWarnings {
    if (root == null) return ToolWarnings()
    fun stringsOf(key: String): List<String> =
        (root.entries[key] as? JsonValue.Arr)?.items
            ?.mapNotNull { (it as? JsonValue.Str)?.value?.takeIf { s -> s.isNotBlank() } }
            .orEmpty()
    fun longOf(key: String): Long = root.longFieldOf(key) ?: 0L
    return when (toolName) {
        "read" -> {
            val notes = stringsOf("notes")
            ToolWarnings(badgeCount = notes.size, lines = notes)
        }
        "edit", "apply_patch" -> {
            val perFile = (root.entries["perFileResults"] as? JsonValue.Arr)?.items.orEmpty()
            var total = 0
            val lines = ArrayList<String>()
            for (item in perFile) {
                val obj = item as? JsonValue.Obj ?: continue
                val w = (obj.entries["warnings"] as? JsonValue.Arr)?.items
                    ?.mapNotNull { (it as? JsonValue.Str)?.value?.takeIf { s -> s.isNotBlank() } }
                    .orEmpty()
                total += w.size
                lines += w
            }
            val rootWarnings = stringsOf("warnings")
            total += rootWarnings.size
            lines += rootWarnings
            ToolWarnings(badgeCount = total, lines = lines)
        }
        "glob" -> {
            val count = longOf("count")
            val limit = longOf("limit")
            val truncated = limit > 0 && count >= limit
            ToolWarnings(
                isTruncated = truncated,
                lines = if (truncated) listOf("limit reached ($count)") else emptyList(),
            )
        }
        "grep" -> {
            val skipped = longOf("skippedUnreadable") + longOf("oversizedFiles") + longOf("cappedFiles")
            val truncated = root.anyBoolFieldOf("limitReached", "outputTruncated")
            ToolWarnings(
                badgeCount = skipped.toInt().coerceAtLeast(0),
                lines = buildList {
                    if (longOf("skippedUnreadable") > 0) add("${longOf("skippedUnreadable")} skipped")
                    if (longOf("oversizedFiles") > 0) add("${longOf("oversizedFiles")} oversized")
                    if (longOf("cappedFiles") > 0) add("${longOf("cappedFiles")} capped")
                    if (truncated) add("truncated")
                },
                isTruncated = truncated,
            )
        }
        "ast_grep" -> {
            val parseErrors = longOf("parseErrorsTotal")
            val truncated = root.anyBoolFieldOf("limitReached")
            ToolWarnings(
                badgeCount = parseErrors.toInt().coerceAtLeast(0),
                lines = buildList {
                    if (parseErrors > 0) add("$parseErrors parse errors")
                    if (truncated) add("truncated")
                },
                isTruncated = truncated,
            )
        }
        "ast_edit" -> {
            val errors = stringsOf("parseErrors")
            ToolWarnings(badgeCount = errors.size, lines = errors)
        }
        else -> ToolWarnings()
    }
}

/** Root-taking overload for [detailsFactsOf] (parse-once). */
internal fun detailsFactsOf(
    toolName: String,
    root: JsonValue.Obj?,
    labels: DetailsFactsLabels = DetailsFactsLabels.Default,
    args: Map<String, JsonValue>? = null,
): List<String> {
    if (root == null) return emptyList()
    // Shared identity normalization (see [toolIdentity]): resolution
    // devices dispatch on their canonical write/apply_patch branch,
    // other names keep the last-segment normalization as before.
    val identity = toolIdentity(toolName, args)
    val name = if (identity.xdDevice != null) identity.canonicalName else identity.normalizedName
    val facts = ArrayList<String>()
    fun exitFact() {
        val code = root.longFieldOf("exitCode", "exit_code")
        if (code != null && code != 0L) facts += labels.exit(code)
    }
    fun timedOutFact() {
        if (root.boolFieldOf("timedOut", "timed_out") == true) facts += labels.timedOut
    }
    fun cancelledFact() {
        if (root.boolFieldOf("cancelled", "canceled") == true) facts += labels.cancelled
    }
    when (name) {
        "bash", "shell" -> {
            exitFact()
            timedOutFact()
            cancelledFact()
            val duration = root.longFieldOf("wallTimeMs", "wall_time_ms", "durationMs", "duration_ms")
            if (duration != null && duration > 0L) facts += formatDuration(duration)
        }
        "eval" -> {
            val duration = root.longFieldOf("wallTimeMs", "wall_time_ms", "durationMs", "duration_ms")
            if (duration != null && duration > EVAL_DURATION_FACT_MIN_MS) facts += formatDuration(duration)
        }
        "read" -> Unit
        "edit" -> {
            val failedIndex = root.longFieldOf("failedIndex", "failed_index")
            if (failedIndex != null) facts += labels.failedAt(failedIndex + 1)
        }
        "apply_patch", "resolve", "write" -> {
            // Flat engine shapes first, then the nested
            // xdev/sourceResultDetails resolve shapes (see
            // [xdDetailsArrayOf]): same counts either way.
            val failed = xdFailedCountOf(root)
            if (failed > 0) facts += labels.failedCount(failed.toLong())
        }
        "ast_edit" -> Unit
        else -> Unit
    }
    return facts
}

/** [argFacts] (from args) + [detailsFacts] (from details), exact
 *  duplicates dropped (first wins). A details timeout token
 *  supersedes the args timeout token: details carry the effective
 *  (clamped) value, args the requested one. */
internal fun mergeFacts(argFacts: List<String>, detailsFacts: List<String>): List<String> {
    if (detailsFacts.isEmpty()) return argFacts
    val detailsTimeout = detailsFacts.any { it.startsWith("⏱ ") }
    val merged = ArrayList<String>(argFacts.size + detailsFacts.size)
    for (fact in argFacts) {
        if (fact in detailsFacts) continue
        if (detailsTimeout && fact.startsWith("⏱ ")) continue
        if (fact !in merged) merged += fact
    }
    for (fact in detailsFacts) {
        if (fact !in merged) merged += fact
    }
    return merged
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
        "git" -> setOf("op")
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
private val AST_EDIT_SECTION_HEADER_REGEX = Regex("""^(.+?) \(\d+ replacements?\):$""")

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
private fun diffLinesOfText(text: String): List<DiffLine> {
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

internal fun parseToolArgs(raw: String): Map<String, JsonValue>? {
    val trimmed = raw.trim()
    if (trimmed.isEmpty() || trimmed[0] != '{') return null
    val parsed = parseToolJsonObject(trimmed) ?: return null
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
    // Multi-file edit/ast_edit/write rows carry their paths in per-file
    // containers; an extra target row under the header would duplicate them.
    if (presentation.editFiles.size > 1 || presentation.writeFiles.size > 1) return false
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

/** One rendered row of a diff: a source line (with its [DiffDisplayRow.Line.sourceIndex]
 *  into the original lines list), or a folded unchanged gap
 *  hiding [DiffDisplayRow.Gap.hidden] lines behind a tappable bar. */
internal sealed interface DiffDisplayRow {
    data class Line(val line: DiffLine, val sourceIndex: Int) : DiffDisplayRow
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
            rows += DiffDisplayRow.Line(lines[i], i)
            i++
            continue
        }
        var j = i + 1
        while (j < lines.size && lines[j].kind == DiffKind.Context) j++
        val runLength = j - i
        if (runLength <= DIFF_FOLD_THRESHOLD) {
            for (k in i until j) rows += DiffDisplayRow.Line(lines[k], k)
        } else {
            val hasBefore = i > 0
            val hasAfter = j < lines.size
            val prefix = if (hasBefore || !hasAfter) DIFF_CONTEXT_KEEP else 0
            val suffix = if (hasAfter || !hasBefore) DIFF_CONTEXT_KEEP else 0
            val hiddenTotal = runLength - prefix - suffix
            val extra = (gapExpanded[gapIndex] ?: 0).coerceIn(0, hiddenTotal)
            val headEnd = i + prefix + extra
            for (k in i until headEnd) rows += DiffDisplayRow.Line(lines[k], k)
            val remainingHidden = hiddenTotal - extra
            if (remainingHidden > 0) {
                rows += DiffDisplayRow.Gap(gapIndex = gapIndex, hidden = remainingHidden)
            }
            for (k in j - suffix until j) rows += DiffDisplayRow.Line(lines[k], k)
            gapIndex++
        }
        i = j
    }
    return rows
}

/** Display number for a folded-diff row: the entry aligned with the
 *  row's [DiffDisplayRow.Line.sourceIndex] in [lineNumbers], falling
 *  back to the line's embedded engine number. */
internal fun diffRowDisplayNumber(row: DiffDisplayRow.Line, lineNumbers: List<String?>?): String? =
    lineNumbers?.getOrNull(row.sourceIndex) ?: row.line.number

/** Gutter width in digits for a diff: widest display number over the
 *  full [lines] list (so folding/expanding gaps never resizes the
 *  gutter), minimum 2. [lineNumbers] entries win over embedded line
 *  numbers; hunk-header rows are ignored. */
internal fun diffGutterDigits(lines: List<DiffLine>, lineNumbers: List<String?>? = null): Int {
    var maxDigits = 2
    for (i in lines.indices) {
        if (isDiffHunkHeader(lines[i])) continue
        val number = lineNumbers?.getOrNull(i) ?: lines[i].number ?: continue
        if (number.length > maxDigits) maxDigits = number.length
    }
    return maxDigits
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
