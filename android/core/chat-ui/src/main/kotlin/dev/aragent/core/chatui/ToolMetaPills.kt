@file:Suppress("TooManyFunctions")

package dev.aragent.core.chatui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.LocalAragentStripeColors
import dev.aragent.core.ui.formatDuration
import dev.aragent.core.ui.formatSessionSize
import dev.aragent.core.ui.tnum
import java.util.Locale

/*
 * Compact icon meta pills for tool headers: pure per-tool formatters
 * returning [MetaPillSegment] specs plus the [ToolMetaPill] composable.
 * Pure formatters use icon TOKENS so they stay Compose-free and testable;
 * [metaPillIconVector] resolves the tokens that already exist in
 * [AragentIcons.Outlined], and callers can pass their own token ->
 * ImageVector mapping for icons added later.
 */

/** Icon token for a meta pill segment. Values map to outline vectors
 *  via [metaPillIconVector] (or a caller-supplied mapping). */
internal enum class MetaPillIcon {
    File,
    Lines,
    Folder,
    GrepMatch,
    Memory,
    Check,
    Blocked,
    Branch,
    Globe,
    Link,
    Todo,
    Ask,
}

/** Semantic color class resolved by [ToolMetaPill] from theme tokens. */
internal enum class MetaPillTone { Neutral, Error, Added, Removed }

/** One compact meta pill: optional icon token + text. [tone] picks the
 *  container/content colors (neutral surface, error container, or the
 *  theme's muted diff added/removed text colors on the neutral surface). */
@Immutable
internal data class MetaPillSegment(
    val text: String = "",
    val icon: MetaPillIcon? = null,
    val tone: MetaPillTone = MetaPillTone.Neutral,
)

/** Soft cap for ordinary meta pill text (counts, durations, labels). */
internal const val META_PILL_MAX_CHARS = 12

/** Hard cap for the error pill (wave 1.1): ~88-96dp so `NotFound`,
 *  `Timeout`, `Denied`, `Invalid` and `exit 128` render uncropped;
 *  longer tokens are faded at the right edge in [ToolMetaPill]. */
internal const val ERROR_PILL_MAX_CHARS = 12

/** Fraction of the error-pill text width where the right fade starts. */
private const val ERROR_PILL_FADE_START_FRACTION = 0.72f

/** Meta pill icon glyph size (12-13dp range). */
internal val META_PILL_ICON_SIZE: Dp = 13.dp

private val META_PILL_CORNER_RADIUS: Dp = 6.dp

private val META_READ_RANGE_REGEX = Regex("""^\d+(?:-\d+)?(?:,\d+(?:-\d+)?)*$""")

private const val HTTP_SUCCESS_MIN = 200
private const val HTTP_SUCCESS_MAX_EXCLUSIVE = 300

private val MEMORY_TOOL_NAMES: Set<String> =
    setOf("memory", "retain", "recall", "reflect", "memory_edit")

/**
 * Hard-cap [text] to at most [maxChars] characters. Text that fits is
 * returned unchanged; longer text keeps its head and ends with a single
 * `…` counted inside the cap. Ellipsis fade semantics: the dropped tail
 * is represented only by the trailing fade ellipsis (never a leading
 * one), and whitespace exposed at the cut is trimmed so `"a …"` cannot
 * appear. Non-positive caps return `""`.
 */
internal fun metaPillTruncate(text: String, maxChars: Int = META_PILL_MAX_CHARS): String = when {
    maxChars <= 0 -> ""
    text.length <= maxChars -> text
    maxChars == 1 -> "…"
    else -> text.take(maxChars - 1).trimEnd() + "…"
}

/** Read pill: a single target shows its requested range (`a-b`) when
 *  present, else its line count, both with the lines icon; multiple
 *  targets show the file count with the file icon. */
internal fun readMetaPills(
    targets: List<String>,
    lineCount: Int?,
    maxChars: Int = META_PILL_MAX_CHARS,
): List<MetaPillSegment> =
    if (targets.size > 1) {
        listOf(
            MetaPillSegment(
                text = metaPillTruncate(targets.size.toString(), maxChars),
                icon = MetaPillIcon.File,
            ),
        )
    } else {
        val range = targets.firstOrNull()?.let(::readRangeSuffix)
        val text = when {
            range != null -> range
            lineCount != null && lineCount > 0 -> lineCount.toString()
            else -> null
        }
        if (text == null) {
            emptyList()
        } else {
            listOf(
                MetaPillSegment(text = metaPillTruncate(text, maxChars), icon = MetaPillIcon.Lines),
            )
        }
    }

private fun readRangeSuffix(target: String): String? {
    val colon = target.lastIndexOf(':')
    if (colon <= 0) return null
    return target.substring(colon + 1).takeIf { META_READ_RANGE_REGEX.matches(it) }
}

/** Write pills: written file count (file icon) plus total line count
 *  (lines icon) when any line is known. */
internal fun writeMetaPills(
    files: List<WriteFileDisplay>,
    maxChars: Int = META_PILL_MAX_CHARS,
): List<MetaPillSegment> {
    if (files.isEmpty()) return emptyList()
    val totalLines = writeLineCountOf(files)
    return buildList {
        add(
            MetaPillSegment(
                text = metaPillTruncate(files.size.toString(), maxChars),
                icon = MetaPillIcon.File,
            ),
        )
        if (totalLines > 0) {
            add(
                MetaPillSegment(
                    text = metaPillTruncate(totalLines.toString(), maxChars),
                    icon = MetaPillIcon.Lines,
                ),
            )
        }
    }
}

/** Edit/apply_patch/ast_edit pills: split `+a` (added tone) and `-d`
 *  (removed tone) segments for the non-zero parts, with a leading
 *  file-count pill for multi-file edits. Empty when nothing changed. */
internal fun editMetaPills(
    stats: DiffStats,
    fileCount: Int,
    maxChars: Int = META_PILL_MAX_CHARS,
): List<MetaPillSegment> = buildList {
    if (fileCount > 1) {
        add(
            MetaPillSegment(
                text = metaPillTruncate(fileCount.toString(), maxChars),
                icon = MetaPillIcon.File,
            ),
        )
    }
    if (stats.added > 0) {
        add(
            MetaPillSegment(
                text = metaPillTruncate("+${stats.added}", maxChars),
                tone = MetaPillTone.Added,
            ),
        )
    }
    if (stats.removed > 0) {
        add(
            MetaPillSegment(
                text = metaPillTruncate("-${stats.removed}", maxChars),
                tone = MetaPillTone.Removed,
            ),
        )
    }
}

/** Meta-pill duration text: the shared [formatDuration] scale, with
 *  sub-second values localized (`141 мс` in Russian locales, `141ms`
 *  elsewhere; wave 1.1). */
internal fun formatMetaDuration(
    millis: Long,
    russianLocale: Boolean = Locale.getDefault().language == "ru",
): String = if (millis > 0L && millis < 1_000L) {
    if (russianLocale) "$millis мс" else "${millis}ms"
} else {
    formatDuration(millis)
}

/** Bash/eval duration pill: duration text only (shared [formatDuration]
 *  scale, `Nms`/`N.Ns`/`NmNs`), no icon and no `×1` badge. Null when no
 *  positive duration is known. */
internal fun durationMetaPill(
    durationMs: Long?,
    russianLocale: Boolean = Locale.getDefault().language == "ru",
): MetaPillSegment? = durationMs?.takeIf { it > 0L }?.let {
    MetaPillSegment(text = formatMetaDuration(it, russianLocale))
}

/** Grep/ast_grep pills: file count (file icon, hidden at zero) and
 *  match count (grep-match icon; zero is kept as `0`). Unknown counts
 *  are omitted. */
internal fun grepMetaPills(
    fileCount: Int?,
    matchCount: Int?,
    maxChars: Int = META_PILL_MAX_CHARS,
): List<MetaPillSegment> = buildList {
    fileCount?.takeIf { it > 0 }?.let {
        add(
            MetaPillSegment(
                text = metaPillTruncate(it.toString(), maxChars),
                icon = MetaPillIcon.File,
            ),
        )
    }
    matchCount?.takeIf { it >= 0 }?.let {
        add(
            MetaPillSegment(
                text = metaPillTruncate(it.toString(), maxChars),
                icon = MetaPillIcon.GrepMatch,
            ),
        )
    }
}

/** Glob/find pill: folder icon plus result count. */
internal fun globMetaPill(
    count: Int?,
    maxChars: Int = META_PILL_MAX_CHARS,
): MetaPillSegment? = count?.takeIf { it >= 0 }?.let {
    MetaPillSegment(
        text = metaPillTruncate(it.toString(), maxChars),
        icon = MetaPillIcon.Folder,
    )
}

/** Task pill: subagent role label (`Explorer` / `Reviewer`); null for
 *  absent or unknown roles. */
internal fun taskMetaPill(
    role: String?,
    maxChars: Int = META_PILL_MAX_CHARS,
): MetaPillSegment? {
    val label = when (role?.trim()?.lowercase()) {
        "explorer" -> "Explorer"
        "reviewer" -> "Reviewer"
        else -> null
    } ?: return null
    return MetaPillSegment(text = metaPillTruncate(label, maxChars))
}

/** Memory pills (wave 1.1): the remembered/hit count (memory icon)
 *  plus a state icon (`Check` only when settled successfully,
 *  `Blocked` with error tone on failure) ONLY for paired tools
 *  (`retain`/`memory_edit`, [pairedState]). Single-pill tools
 *  (`recall`/`reflect`/`memory`) render just `[▣ N]` — no false check,
 *  including for a zero hit count; running single-pill calls with no
 *  count render nothing. */
internal fun memoryMetaPills(
    count: Int?,
    failed: Boolean,
    running: Boolean = false,
    pairedState: Boolean = true,
    maxChars: Int = META_PILL_MAX_CHARS,
): List<MetaPillSegment> = buildList {
    count?.takeIf { it >= 0 }?.let {
        add(
            MetaPillSegment(
                text = metaPillTruncate(it.toString(), maxChars),
                icon = MetaPillIcon.Memory,
            ),
        )
    }
    if (!pairedState && !failed) return@buildList
    when {
        failed -> add(
            MetaPillSegment(
                icon = MetaPillIcon.Blocked,
                tone = MetaPillTone.Error,
            ),
        )
        pairedState && !running -> add(MetaPillSegment(icon = MetaPillIcon.Check))
    }
}

/** Todo pill: `done/total` progress with the checkbox icon (empty when
 *  nothing is countable). */
internal fun todoMetaPill(
    counts: TodoCounts?,
    maxChars: Int = META_PILL_MAX_CHARS,
): MetaPillSegment? = todoHeaderProgress(counts)?.let {
    MetaPillSegment(
        text = metaPillTruncate(it, maxChars),
        icon = MetaPillIcon.Todo,
    )
}

/** Ask pill: `answered/total` questions with the help icon; null when
 *  total is unknown. */
internal fun askMetaPill(
    answered: Int,
    total: Int,
    maxChars: Int = META_PILL_MAX_CHARS,
): MetaPillSegment? {
    if (total <= 0) return null
    val clamped = answered.coerceIn(0, total)
    return MetaPillSegment(
        text = metaPillTruncate("$clamped/$total", maxChars),
        icon = MetaPillIcon.Ask,
    )
}

/** Git pill: current branch (branch icon) when present, otherwise the
 *  changed-file count (file icon) — never both. */
internal fun gitMetaPills(
    branch: String?,
    fileCount: Int?,
    maxChars: Int = META_PILL_MAX_CHARS,
): List<MetaPillSegment> {
    val branchLabel = branch?.trim()?.takeIf { it.isNotEmpty() }
    return when {
        branchLabel != null -> listOf(
            MetaPillSegment(
                text = metaPillTruncate(branchLabel, maxChars),
                icon = MetaPillIcon.Branch,
            ),
        )
        else -> fileCount?.takeIf { it >= 0 }?.let {
            listOf(
                MetaPillSegment(
                    text = metaPillTruncate(it.toString(), maxChars),
                    icon = MetaPillIcon.File,
                ),
            )
        } ?: emptyList()
    }
}

/** Web search pill: globe icon plus result count. */
internal fun webSearchMetaPill(
    count: Int?,
    maxChars: Int = META_PILL_MAX_CHARS,
): MetaPillSegment? = count?.takeIf { it >= 0 }?.let {
    MetaPillSegment(
        text = metaPillTruncate(it.toString(), maxChars),
        icon = MetaPillIcon.Globe,
    )
}

/** Web fetch pill: link icon plus fetched size, falling back to the
 *  HTTP status code when the size is unknown; non-2xx responses always
 *  show the code. Null when neither is known. */
internal fun webFetchMetaPill(
    statusCode: Int?,
    sizeBytes: Int?,
    maxChars: Int = META_PILL_MAX_CHARS,
): MetaPillSegment? {
    val sizeText = formatSessionSize(sizeBytes?.takeIf { it >= 0 }?.toLong())
    val codeText = statusCode?.toString()
    val text = when {
        statusCode != null &&
            (statusCode < HTTP_SUCCESS_MIN || statusCode >= HTTP_SUCCESS_MAX_EXCLUSIVE) -> codeText
        sizeText != null -> sizeText
        else -> codeText
    } ?: return null
    return MetaPillSegment(
        text = metaPillTruncate(text, maxChars),
        icon = MetaPillIcon.Link,
    )
}

/** Error pill: one short word/number in error tone. An explicit
 *  [exitCode] wins (numeric pill); otherwise an `exit N`/`exit code N`
 *  message collapses to `exit N`, else the first whitespace token of
 *  [message] (trailing punctuation stripped, so `NotFound:` keeps
 *  its full uncropped word) is used. Blank messages yield null. The
 *  hard cap ([maxChars], default [ERROR_PILL_MAX_CHARS]) runs through
 *  [metaPillTruncate] (trailing `…` counted inside the cap). */
internal fun errorPillSegment(
    message: String,
    exitCode: Int? = null,
    maxChars: Int = ERROR_PILL_MAX_CHARS,
): MetaPillSegment? {
    val trimmed = message.trim()
    val text = if (exitCode != null) {
        metaPillTruncate(exitCode.toString(), maxChars)
    } else {
        val raw = exitCodeTextOf(trimmed)
            ?: trimmed.split(WHITESPACE_RUN_REGEX).firstOrNull { it.isNotEmpty() }
                ?.trimEnd(':', ';', ',', '.')
            ?: return null
        metaPillTruncate(raw, maxChars)
    }
    return MetaPillSegment(text = text, tone = MetaPillTone.Error)
}

/** `exit 128` / `exit code 128` at the message head -> `exit 128`;
 *  anything else yields null. */
private fun exitCodeTextOf(message: String): String? {
    val parts = message.split(WHITESPACE_RUN_REGEX).filter { it.isNotEmpty() }
    if (parts.firstOrNull()?.equals("exit", ignoreCase = true) != true) return null
    val number = when {
        parts.getOrNull(1)?.equals("code", ignoreCase = true) == true ->
            parts.getOrNull(2)
        else -> parts.getOrNull(1)
    }
    return number?.takeIf { it.all(Char::isDigit) }?.let { "exit $it" }
}

/**
 * Meta pill segments for one tool call, dispatched by canonical tool
 * name. Pure formatting over the built [ToolPresentation] plus engine
 * `details`/args where the presentation does not project them:
 * - read: single range/line count (lines icon) or multi file count;
 * - write: file count + written lines;
 * - edit/apply_patch/ast_edit: `+a/-d`, multi-file count prefix;
 * - bash/shell/eval: duration text only (no icon, no `×1`);
 * - grep/ast_grep: file + match counts;
 * - glob/find: folder + count;
 * - task: `Explorer` / `Reviewer` label;
 * - memory family (memory/retain/recall/reflect/memory_edit): count +
 *   check/blocked state;
 * - todo: `done/total`; ask: `answered/total`;
 * - git: branch or changed-file count;
 * - web_search: globe + count; web_fetch: link + size/code.
 * Every other tool returns an empty list. Failure pills are separate:
 * callers render [errorPillSegment] instead when the call failed.
 */
@Suppress("LongMethod", "CyclomaticComplexMethod")
internal fun toolMetaPills(
    tool: ToolRun,
    presentation: ToolPresentation,
    maxChars: Int = META_PILL_MAX_CHARS,
): List<MetaPillSegment> {
    val args = parseToolArgs(tool.args)
    val detailsRoot = parseToolJsonObject(tool.detailsJson)
    val name = presentation.canonicalToolName.ifEmpty {
        toolIdentity(tool.name, args).canonicalName
    }
    return when (name) {
        "read" -> readMetaPills(presentation.readTargets, presentation.readLineCount, maxChars)
        "write" -> writeMetaPills(presentation.writeFiles, maxChars)
        "edit", "apply_patch", "ast_edit" -> editMetaPills(
            stats = diffStatsOf(presentation.diffLines),
            fileCount = presentation.editFiles.size,
            maxChars = maxChars,
        )
        "bash", "shell", "eval" -> listOfNotNull(
            durationMetaPill(
                tool.durationMs ?: detailsRoot?.longFieldOf(
                    "wallTimeMs",
                    "wall_time_ms",
                    "durationMs",
                    "duration_ms",
                ),
            ),
        )
        "grep", "ast_grep" -> {
            val groups = presentation.grepGroups
            val fileCount = detailsRoot?.longFieldOf("matchingFiles", "matching_files")
                ?.toInt()
                ?: groups.size.takeIf { groups.isNotEmpty() }
            val matchCount = detailsRoot?.longFieldOf(
                "matches",
                "totalMatches",
                "total_matches",
                "match_count",
                "matchCount",
            )?.toInt()
                ?: groups.sumOf { it.matches.size }.takeIf { groups.isNotEmpty() }
            grepMetaPills(fileCount, matchCount, maxChars)
        }
        "glob", "find" -> {
            val count = detailsRoot?.longFieldOf("count")?.toInt()
                ?: splitVerbatimLines(presentation.outputText).count { it.isNotBlank() }
            listOfNotNull(globMetaPill(count, maxChars))
        }
        "task" -> listOfNotNull(
            taskMetaPill(
                verbatimStringArg(args, "agent_type")
                    ?: partialStringField(tool.args, "agent_type")
                    ?: partialStringField(tool.argsPreview, "agent_type"),
                maxChars,
            ),
        )
        in MEMORY_TOOL_NAMES -> {
            val count = detailsRoot?.longFieldOf("count")?.toInt()
                ?: (args?.get("items") as? JsonValue.Arr)?.items?.size
            memoryMetaPills(
                count = count,
                failed = tool.isError || presentation.detailsFailed,
                running = tool.running,
                // Wave 1.1: paired `[▣ N | ✓]`/`[▣ N | ⊘]` state only for
                // Retain/MemoryEdit; Recall stays a single `[▣ N]` pill.
                pairedState = name == "retain" || name == "memory_edit",
                maxChars = maxChars,
            )
        }
        "todo" -> listOfNotNull(todoMetaPill(presentation.todoCounts, maxChars))
        "ask" -> listOfNotNull(
            askMetaPill(
                answered = presentation.askAnswers.size,
                total = askQuestionsOf(args, tool).size,
                maxChars = maxChars,
            ),
        )
        "git" -> {
            val op = verbatimStringArg(args, "op")
            val branch = gitBranchOf(detailsRoot, presentation.outputText)
            val fileCount = detailsRoot?.longFieldOf("count")?.toInt()
                ?: gitStatusFileCountOf(detailsRoot, op)
            gitMetaPills(branch, fileCount, maxChars)
        }
        "web_search" -> {
            val count = detailsRoot?.longFieldOf("count", "sourceCount", "source_count")?.toInt()
                ?: detailsRoot?.arrayFieldOf("sources")?.size
                ?: presentation.sources.size.takeIf { it > 0 }
                ?: webSearchSourceCount(presentation.outputText)
                    .takeIf { presentation.outputText.isNotBlank() }
            listOfNotNull(webSearchMetaPill(count, maxChars))
        }
        "web_fetch" -> {
            val statusCode = detailsRoot?.longFieldOf("status")?.toInt()
            val sizeBytes = presentation.outputText
                .takeIf { it.isNotEmpty() }
                ?.encodeToByteArray()?.size
            listOfNotNull(webFetchMetaPill(statusCode, sizeBytes, maxChars))
        }
        else -> emptyList()
    }
}

private fun gitBranchOf(detailsRoot: JsonValue.Obj?, outputText: String): String? =
    detailsRoot?.stringFieldOf("branch")?.trim()?.takeIf { it.isNotEmpty() }
        ?: splitVerbatimLines(outputText).firstNotNullOfOrNull { line ->
            val trimmed = line.trim()
            if (!trimmed.startsWith("branch:")) return@firstNotNullOfOrNull null
            trimmed.removePrefix("branch:").trim().takeIf { it.isNotEmpty() }
        }

private fun gitStatusFileCountOf(detailsRoot: JsonValue.Obj?, op: String?): Int? {
    if (detailsRoot == null || op != "status") return null
    val staged = detailsRoot.longFieldOf("staged") ?: 0L
    val unstaged = detailsRoot.longFieldOf("unstaged") ?: 0L
    val untracked = detailsRoot.longFieldOf("untracked") ?: 0L
    val total = staged + unstaged + untracked
    return total.takeIf { it > 0 }?.toInt()
}

/** Default token -> vector mapping into [AragentIcons.Outlined]:
 *  File/Lines/GrepMatch/Memory resolve to the ATT-24 wave-1.1 outline
 *  glyphs (FileSheet/SubjectLines/GrepMatch/MemoryChip); the rest to
 *  pre-existing members. Callers can still override via [ToolMetaPill]. */
internal fun metaPillIconVector(icon: MetaPillIcon): ImageVector? = when (icon) {
    MetaPillIcon.File -> AragentIcons.Outlined.FileSheet
    MetaPillIcon.Lines -> AragentIcons.Outlined.SubjectLines
    MetaPillIcon.GrepMatch -> AragentIcons.Outlined.GrepMatch
    MetaPillIcon.Memory -> AragentIcons.Outlined.MemoryChip
    MetaPillIcon.Folder -> AragentIcons.Outlined.Folder
    MetaPillIcon.Branch -> AragentIcons.Outlined.GitBranch
    MetaPillIcon.Check -> AragentIcons.Outlined.Check
    MetaPillIcon.Blocked -> AragentIcons.Outlined.ErrorOutline
    MetaPillIcon.Globe -> AragentIcons.Outlined.Language
    MetaPillIcon.Link -> AragentIcons.Outlined.GlobeDownload
    MetaPillIcon.Todo -> AragentIcons.Outlined.CheckBoxOutline
    MetaPillIcon.Ask -> AragentIcons.Outlined.HelpOutline
}

/**
 * One compact tool meta pill: `surfaceContainerHigh` fill (or
 * `errorContainer` for [MetaPillTone.Error]), 6dp corners, no border,
 * tnum text, and a 12-13dp leading icon resolved through [iconFor].
 * Diff tones keep the neutral fill and tint text with the theme stripe
 * `diffAdded`/`diffRemoved` colors. Long text is hard-capped via
 * [metaPillTruncate] first; the single-line ellipsis overflow is a
 * second visual guard when measured width is tighter than the char cap.
 * Non-clickable, so it stays compact.
 */
@Composable
@Suppress("FunctionNaming")
internal fun ToolMetaPill(
    spec: MetaPillSegment,
    modifier: Modifier = Modifier,
    iconFor: (MetaPillIcon) -> ImageVector? = ::metaPillIconVector,
    iconSize: Dp = META_PILL_ICON_SIZE,
    maxChars: Int = META_PILL_MAX_CHARS,
) {
    val text = metaPillTruncate(spec.text, maxChars)
    val token = spec.icon
    val icon = token?.let(iconFor)
    if (text.isEmpty() && icon == null) return
    val spacing = LocalAragentSpacingTokens.current
    val stripeColors = LocalAragentStripeColors.current
    val container = when (spec.tone) {
        MetaPillTone.Neutral, MetaPillTone.Added, MetaPillTone.Removed ->
            MaterialTheme.colorScheme.surfaceContainerHigh
        MetaPillTone.Error -> MaterialTheme.colorScheme.errorContainer
    }
    val content = when (spec.tone) {
        MetaPillTone.Neutral -> MaterialTheme.colorScheme.onSurfaceVariant
        MetaPillTone.Error -> MaterialTheme.colorScheme.onErrorContainer
        MetaPillTone.Added -> stripeColors.diffAdded
        MetaPillTone.Removed -> stripeColors.diffRemoved
    }
    val shape = RoundedCornerShape(META_PILL_CORNER_RADIUS)
    // Wave 1.1: over-cap error text fades softly at the right edge
    // instead of ending on a hard crop.
    val errorFade = spec.tone == MetaPillTone.Error && spec.text.length > maxChars
    Row(
        modifier = modifier
            .clip(shape)
            .background(container, shape)
            .padding(horizontal = spacing.dense, vertical = spacing.xxs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        if (icon != null) {
            Icon(
                imageVector = icon,
                contentDescription = if (text.isEmpty()) token?.name else null,
                tint = content,
                modifier = Modifier.size(iconSize),
            )
        }
        if (text.isNotEmpty()) {
            Text(
                text = text,
                style = AragentMono.label.tnum,
                color = content,
                maxLines = 1,
                softWrap = false,
                overflow = TextOverflow.Ellipsis,
                modifier = if (errorFade) {
                    Modifier.drawWithContent {
                        drawContent()
                        val fadeStart = size.width * ERROR_PILL_FADE_START_FRACTION
                        drawRect(
                            brush = Brush.horizontalGradient(
                                colors = listOf(Color.Transparent, Color.Black),
                                startX = fadeStart,
                                endX = size.width,
                            ),
                            topLeft = Offset(fadeStart, 0f),
                            size = Size(size.width - fadeStart, size.height),
                            blendMode = BlendMode.DstOut,
                        )
                    }
                } else {
                    Modifier
                },
            )
        }
    }
}
