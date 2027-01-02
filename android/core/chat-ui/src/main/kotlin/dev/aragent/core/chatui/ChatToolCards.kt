package dev.aragent.core.chatui

import android.graphics.BitmapFactory
import android.util.Base64
import android.widget.Toast
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.Canvas
import androidx.compose.material3.Icon
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.IconButton
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.withFrameNanos
import androidx.compose.runtime.produceState
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.ProvidableCompositionLocal
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.layout.ContentScale
import androidx.compose.runtime.setValue
import androidx.compose.runtime.State
import kotlinx.coroutines.delay
import androidx.compose.ui.Alignment
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.Dp
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.BlockOutputShape
import dev.aragent.core.ui.BlockRole
import dev.aragent.core.ui.BlockSlot
import dev.aragent.core.ui.LocalBlockMaxHeight
import dev.aragent.core.ui.verticalStripeRail
import dev.aragent.core.ui.ScrollableBlockBody
import dev.aragent.core.ui.fileTypeIcon
import dev.aragent.core.ui.LocalAragentColors
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.tnum
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.SyntaxHighlighter

import dev.aragent.core.ui.FullScreenDialog
import dev.aragent.core.ui.formatDuration
import dev.aragent.core.ui.AragentMenuItem
import dev.aragent.core.ui.AragentPill
import dev.aragent.core.ui.MarkdownText
import dev.aragent.core.ui.LocalToolSyntaxColors
import dev.aragent.core.ui.ToolSyntaxColors
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.rememberReduceMotion
import dev.aragent.core.ui.systemFontWeightAdjustment
import dev.aragent.core.ui.LocalAragentStripeColors
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Constraints
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.flow.first
import kotlin.math.roundToInt

private const val ERROR_EXCERPT_MAX_LINES = 3


/**
 * Elapsed label for a settled, non-error tool, in the shared OMP
 * `formatDuration` scale (Formatters.kt; OMP packages/utils/src/format.ts:10-27)
 * also used by the turn footer. Settled tools label only from their
 * explicit [ToolRun.durationMs] (> 0) — never a finished-started span.
 * Null while running/failed or when no explicit duration is known.
 * Sub-second positive durations render as `Nms`.
 */
internal fun toolElapsedLabel(tool: ToolRun): String? =
    if (tool.running || tool.isError) null else toolPillLabel(tool, nowMs = 0L)

/** Payload size above which a tool presentation is built off the Main
 *  thread (A13 remainder): ordinary cards keep the synchronous digest
 *  path; very large args/details/output payloads parse on Default
 *  behind the previous (or minimal fallback) presentation. */
internal const val TOOL_PRESENTATION_ASYNC_MIN_CHARS = 64 * 1024

internal fun toolPresentationPayloadChars(tool: ToolRun): Int =
    tool.args.length + tool.detailsJson.length + tool.output.length + tool.partialOutput.length +
        tool.argsPreview.length + tool.editContextBefore.length + tool.editContextAfter.length

private fun fallbackToolPresentation(tool: ToolRun): ToolPresentation = ToolPresentation(
    header = tool.name,
    inputText = tool.argsPreview.ifBlank { tool.args },
    outputText = tool.partialOutput.ifBlank { tool.output },
    diffLines = null,
    primaryText = tool.output.ifBlank { tool.partialOutput },
    collapsedInput = tool.argsPreview.ifBlank { tool.args },
    argsText = tool.args,
    canonicalToolName = tool.name.lowercase(),
)

/** Header title style for a tool card: the `think` tool renders italic
 *  (mirroring the inline thinking block); every other tool keeps [base]. */
internal fun toolTitleStyle(base: TextStyle, toolName: String): TextStyle =
    if (ToolRendererRegistry.specFor(toolName).titleItalic) {
        base.copy(fontStyle = FontStyle.Italic)
    } else {
        base
    }

/** Whether an expanded payload renders as markdown: only generic
 *  payloads — `write` content is code (verbatim mono, never bold
 *  proportional), eval code is verbatim mono, and italic-title
 *  tools (think) render plain text. Pure; unit-tested. */
internal fun payloadUsesMarkdown(
    canonicalToolName: String,
    spec: ToolSpec,
    expandedText: String,
    argsText: String,
): Boolean =
    canonicalToolName != "write" &&
        spec.payloadMarkdown &&
        spec.commandMode != ToolCommandMode.Eval &&
        !spec.titleItalic &&
        argsText.isNotBlank() &&
        expandedText == argsText

/** Final `task` subagent report renders as Markdown once the call
 *  settled successfully; running partials and failures stay mono. */
private fun taskReportUsesMarkdown(
    canonicalToolName: String,
    running: Boolean,
    failed: Boolean,
): Boolean = canonicalToolName == "task" && !running && !failed

/** Output body for a settled `task` report (Markdown) vs every other
 *  output (verbatim monospace). */
@Composable
private fun taskReportBody(
    text: String,
    markdown: Boolean,
    wrap: Boolean = true,
    modifier: Modifier = Modifier,
) {
    if (markdown) {
        MarkdownText(text = text, modifier = modifier, selectable = false)
    } else {
        Text(
            text = text,
            style = AragentMono.label,
            color = LocalToolSyntaxColors.current.output,
            softWrap = wrap,
            modifier = modifier,
        )
    }
}

/** Start instant for running elapsed arithmetic: [ToolRun.startedAt]
 *  when known, else the creation stamp. Settled tools never use it. */
private fun ToolRun.toolStartMs(): Long? = startedAt ?: createdAt

/** Ticking elapsed label for a still-running tool, same [formatDuration]
 *  scale as the finished [toolElapsedLabel]; null when not running, when
 *  the start instant is missing, or when [nowMs] precedes it. Sub-second
 *  elapsed renders as `Nms` (including `0ms`). */
internal fun runningElapsedLabel(tool: ToolRun, nowMs: Long): String? {
    if (!tool.running) return null
    val start = tool.toolStartMs() ?: return null
    val elapsedMs = nowMs - start
    if (elapsedMs < 0L) return null
    return formatDuration(elapsedMs)
}

/** Whether the realtime elapsed ticker should run for [tool]. */
internal fun runningElapsedTickEnabled(tool: ToolRun): Boolean =
    tool.running && tool.toolStartMs() != null

/** Pill label for one tool: running elapsed (realtime via [nowMs]) or,
 *  for a settled tool, only its explicit backend duration
 *  ([ToolRun.durationMs] > 0) — never a finished-started/created span.
 *  Includes failed tools (the pill reports time, not status). Null
 *  when no elapsed/duration is known or it is not positive. */
internal fun toolPillLabel(tool: ToolRun, nowMs: Long): String? {
    if (tool.running) return runningElapsedLabel(tool, nowMs)
    return tool.durationMs?.takeIf { it > 0L }?.let { formatDuration(it) }
}


/** Aggregate duration for a group/digest pill: the sum of positive
 *  explicit durations of settled tools, plus for each running tool
 *  its live elapsed ([nowMs] - start) when supplied. Settled tools
 *  never contribute a finished-started/created span. Null when
 *  nothing is countable. */
internal fun aggregateDurationMs(tools: List<ToolRun>, nowMs: Long? = null): Long? {
    var sumMs = 0L
    var hasCountable = false
    for (tool in tools) {
        if (tool.running) {
            val start = tool.toolStartMs()
            if (start != null && nowMs != null) {
                val elapsedMs = nowMs - start
                if (elapsedMs > 0L) {
                    sumMs += elapsedMs
                    hasCountable = true
                }
            }
        } else {
            tool.durationMs?.takeIf { it > 0L }?.let {
                sumMs += it
                hasCountable = true
            }
        }
    }
    return sumMs.takeIf { hasCountable && it > 0L }
}

/** Aggregate pill label ([aggregateDurationMs] formatted); null when
 *  no aggregate duration is known. */
internal fun aggregatePillLabel(tools: List<ToolRun>, nowMs: Long? = null): String? =
    aggregateDurationMs(tools, nowMs)?.let { formatDuration(it) }

/** Whether the realtime pill ticker should run for a group/digest. */
internal fun aggregateElapsedTickEnabled(tools: List<ToolRun>): Boolean =
    tools.any { runningElapsedTickEnabled(it) }


/** Header status word for policy-denied tools (wire `Denied`). */
internal const val TOOL_DENIED_STATUS_LABEL = "Denied"

/** Execution state of a tool (accent/pill styling; no icon indicator).
 *  No pending flag exists on [ToolRun], so [Pending] is the aggregate
 *  fallback (empty/mixed groups); every error — benign skips
 *  included — is [Failed] for presentation, except a policy [Denied]
 *  which keeps its own monochrome status distinct from a failure. */
internal enum class ToolStatusKind { Running, Succeeded, Failed, Denied, Pending }

internal fun toolStatusKind(tool: ToolRun, detailsFailed: Boolean = toolDetailsFailed(tool)): ToolStatusKind = when {
    tool.running -> ToolStatusKind.Running
    tool.isDenied() -> ToolStatusKind.Denied
    tool.isError || detailsFailed -> ToolStatusKind.Failed
    else -> ToolStatusKind.Succeeded
}

/** Aggregate for grouped cards and the turn digest: running wins, then
 *  any failure, then all-done (a pure denial set is [Denied]); anything
 *  else (empty or a mix without a winner) stays neutral (pending). */
internal fun aggregateToolStatusKind(tools: List<ToolRun>): ToolStatusKind = when {
    tools.any { it.running } -> ToolStatusKind.Running
    tools.any { toolStatusKind(it) == ToolStatusKind.Failed } -> ToolStatusKind.Failed
    tools.isNotEmpty() && tools.all { toolStatusKind(it) == ToolStatusKind.Succeeded } ->
        ToolStatusKind.Succeeded
    tools.isNotEmpty() && tools.all {
        toolStatusKind(it) == ToolStatusKind.Succeeded || toolStatusKind(it) == ToolStatusKind.Denied
    } -> ToolStatusKind.Denied
    else -> ToolStatusKind.Pending
}

/** First [maxLines] non-blank trimmed lines of a failed call's error
 *  output for the inline collapsed excerpt; lazy over long outputs. */
internal fun errorExcerptLines(
    text: String,
    maxLines: Int = ERROR_EXCERPT_MAX_LINES,
): List<String> = if (maxLines <= 0) {
    emptyList()
} else {
    text.lineSequence()
        .map { it.trim() }
        .filter { it.isNotEmpty() }
        .take(maxLines)
        .toList()
}


/** Inline Glob composition cap; overflow collapses to a `+N` marker. */
internal const val GLOB_COMPOSED_PATH_LIMIT = 60

/** Visible-prefix + hidden-count split for the bounded Glob flow. */
internal data class GlobVisiblePaths(
    val paths: List<String>,
    val hiddenCount: Int,
)

/** First [limit] paths plus hidden remainder count. */
internal fun globVisiblePaths(
    paths: List<String>,
    limit: Int = GLOB_COMPOSED_PATH_LIMIT,
): GlobVisiblePaths {
    if (limit < 0) return GlobVisiblePaths(emptyList(), paths.size)
    return if (paths.size <= limit) {
        GlobVisiblePaths(paths, 0)
    } else {
        GlobVisiblePaths(paths.subList(0, limit), paths.size - limit)
    }
}

/** Alpha for folded content synced to the fold tween's [fraction]:
 *  invisible until the block is 55% open, fully opaque at 100%, so text
 *  never appears ahead of the height animation in either direction. */
internal fun foldContentAlpha(fraction: Float): Float =
    ((fraction - 0.55f) / 0.45f).coerceIn(0f, 1f)


/** Shared wall-clock ticker (epoch ms) advanced by the host's poll
 *  loop while a turn runs (AgentChatViewModel.tickerMs); frozen when
 *  idle. Provided once at the chat screen root — running-pill leaves
 *  read it inside derivedStateOf so only the pill subtree recomposes
 *  per tick, never the whole card. Default 0 = no host ticker:
 *  leaves fall back to the composition-time wall clock. */
val LocalTickerMs: ProvidableCompositionLocal<MutableState<Long>> =
    staticCompositionLocalOf { mutableStateOf(0L) }

/** Per-file diff row expansion for multi-file edits: rows default
 *  expanded when the parent card expands (the collapsed set starts
 *  empty, staged files included); the per-file toggle only moves
 *  the path in/out of [collapsed]. Pure; unit-tested. */
internal fun editFileExpanded(path: String, collapsed: Set<String>): Boolean =
    path !in collapsed

/** Collapsed set after toggling one file row to [expanded]. */
internal fun collapsedEditFilesAfter(
    current: Set<String>,
    path: String,
    expanded: Boolean,
): Set<String> = if (expanded) current - path else current + path

/** Unified `.out-warn` footer text lines (owner plan): at most 2
 *  visible lines plus a `+N` remainder suffix. */
@Suppress("ReturnCount")
internal fun warnFooterLines(warnings: ToolWarnings): List<String> {
    if (warnings.lines.isEmpty()) return emptyList()
    val visible = warnings.lines.take(2)
    if (warnings.lines.size <= 2) return visible
    return visible.dropLast(1) + (visible.last() + " +" + (warnings.lines.size - 2))
}

@Composable
@Suppress("FunctionNaming")
internal fun OutputWarnFooter(warnings: ToolWarnings) {
    val lines = warnFooterLines(warnings)
    if (lines.isEmpty() && !warnings.isTruncated) return
    Column(modifier = Modifier.fillMaxWidth()) {
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        Text(
            text = if (lines.isEmpty()) "truncated" else lines.joinToString("\n"),
            style = MaterialTheme.typography.labelSmall,
            color = LocalAragentColors.current.muted,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            softWrap = true,
            modifier = Modifier
                .fillMaxWidth()
                .padding(top = LocalAragentSpacingTokens.current.xs),
        )
    }
}

internal fun isGrepMetaLine(line: String): Boolean =
    line.trimStart().startsWith("meta:")

/** Inline grep preview trailer: drops ast_grep `meta:` lines (they stay
 *  in the full-text dialog only, §6). */
internal fun previewGrepTrailer(trailer: List<String>): List<String> =
    trailer.filterNot(::isGrepMetaLine)

/** Compact preview threshold for completed long tool outputs (§5). */
internal const val LONG_OUTPUT_PREVIEW_LINES = 12

internal fun isLongOutputPreview(text: String): Boolean =
    text.lineSequence().count() > LONG_OUTPUT_PREVIEW_LINES

/** Command/code tool families whose FullView body defaults to no-wrap
 *  (`wrap = false`): bash/shell, git and eval keep their original line
 *  grid; everything else still opens wrapped. Pure for unit tests. */
private val FULL_VIEW_NO_WRAP_TOOLS = setOf("bash", "shell", "git", "eval")

internal fun fullViewDefaultsNoWrap(toolName: String): Boolean =
    toolName.trim().lowercase() in FULL_VIEW_NO_WRAP_TOOLS

/** Output-copy payload shared by the overflow menu and the output
 *  compartment: live partial output while running, else final output
 *  falling back to the synthesized full text, noise stripped. Pure. */
internal fun toolOutputCopyText(
    running: Boolean,
    partialOutput: String,
    output: String,
    fallback: String,
): String = stripOutputNoise(
    if (running && partialOutput.isNotEmpty()) {
        partialOutput
    } else {
        output.ifBlank { fallback }
    },
)

/** Standalone fold ellipsis row (`DiffLine("…", Context, null)` from
 *  ast_edit section diffs): renders as a 1dp hairline aligned at the
 *  code column like hunk/fold rows, and carries no line number. */
internal fun isDiffEllipsisRow(line: DiffLine): Boolean =
    line.kind == DiffKind.Context && line.number == null && line.text == "…"

/** Drops a leading shell/REPL pseudo-prompt (`$ `, `>>> `) from command
 *  text rendered in CodeOutput cards; other text passes through. */
internal fun stripCommandPseudoPrompt(text: String): String = when {
    text.startsWith("$ ") -> text.removePrefix("$ ")
    text.startsWith(">>> ") -> text.removePrefix(">>> ")
    else -> text
}

/** Display domain of a web-search source URL (scheme, path, query and
 *  port stripped); falls back to the trimmed URL when no host parses. */
internal fun webSourceDomain(url: String): String {
    val trimmed = url.trim()
    // Scheme-less input containing '@' (e.g. "a@b" fragments) is not a
    // host: keep the original text rather than inventing a domain.
    val authority = trimmed
        .substringAfter("://", missingDelimiterValue = trimmed)
        .substringBefore('/')
        .substringBefore('?')
        .substringBefore('#')
        .substringAfterLast('@')
    val host = if (authority.startsWith("[")) {
        authority.substringBefore(']') + "]"
    } else {
        authority.substringBefore(':')
    }
    return when {
        trimmed.isEmpty() -> ""
        !trimmed.contains("://") && trimmed.contains('@') -> trimmed
        else -> host.lowercase().ifBlank { trimmed }
    }
}

/** Two-stroke angle glyph: two adjacent sides, no third side. Drawn as
 *  the collapsed apex-down shape and rotated 150ms via graphicsLayer
 *  (0° collapsed / 180° expanded, §4); rotation is disabled under
 *  Reduce Motion. */
@Composable
fun ChevronGlyph(expanded: Boolean, modifier: Modifier = Modifier) {
    val color = MaterialTheme.colorScheme.onSurfaceVariant
    val reduceMotion = rememberReduceMotion()
    val rotation by animateFloatAsState(
        targetValue = if (expanded) 180f else 0f,
        animationSpec = tween(
            durationMillis = if (reduceMotion) 0 else 150,
            easing = FastOutSlowInEasing,
        ),
        label = "chevron-rotation",
    )
    Canvas(
        modifier = modifier
            .size(LocalAragentDimensTokens.current.iconSm)
            .graphicsLayer { rotationZ = rotation },
    ) {
        val stroke = 1.5.dp.toPx()
        val apexY = size.height * 0.65f
        val armY = size.height * 0.3f
        val left = Offset(size.width * 0.15f, armY)
        val right = Offset(size.width * 0.85f, armY)
        val apex = Offset(size.width / 2f, apexY)
        drawLine(color, left, apex, stroke, StrokeCap.Round)
        drawLine(color, apex, right, stroke, StrokeCap.Round)
    }
}

/** Colored ASCII diff stats (`+N/-M`, slash dim); no-op when empty. */
private fun AnnotatedString.Builder.appendDiffStats(
    stats: DiffStats,
    addedColor: Color,
    removedColor: Color,
    dimColor: Color,
) {
    if (stats.added <= 0 && stats.removed <= 0) return
    if (stats.added > 0) {
        withStyle(SpanStyle(color = addedColor)) {
            append("+${stats.added}")
        }
    }
    if (stats.added > 0 && stats.removed > 0) {
        withStyle(SpanStyle(color = dimColor)) { append("/") }
    }
    if (stats.removed > 0) {
        withStyle(SpanStyle(color = removedColor)) {
            append("-${stats.removed}")
        }
    }
}



/** Truncation footer: OMP-style hidden-count label. No in-body ↗
 *  duplicate — the header arrow owns the icon affordance; tapping the
 *  label itself still opens the full view with a 48dp target. */
@Composable
private fun TruncatedFooter(label: String, onOpen: () -> Unit) {
    val syntax = LocalToolSyntaxColors.current
    val dimens = LocalAragentDimensTokens.current
    Text(
        text = label,
        style = MaterialTheme.typography.labelMedium,
        color = syntax.meta,
        softWrap = true,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = dimens.touchTarget)
            .clip(MaterialTheme.shapes.small)
            .clickable(onClick = onOpen),
    )
}

private val NOTE_INTERPRETED_PATHS_REGEX = Regex("""^Note: interpreted as \d+ paths:\s*(.*)$""")
private val NOTE_INTERPRETED_COUNT_REGEX = Regex("""^Note: interpreted as (\d+) paths:""")
private val FULL_TEXT_SECTION_SEPARATOR_REGEX = Regex("""^─{2,}\s*(.*?)\s*─{2,}$""")
private val SNAPSHOT_LINE_REGEX = Regex("""^\[([^#\]]+)#[^\]]+\]$""")

private fun readTargetBasePath(target: String): String {
    val trimmed = target.trim()
    val colon = trimmed.lastIndexOf(':')
    if (colon <= 0) return trimmed
    val suffix = trimmed.substring(colon + 1)
    val selector = suffix.isNotEmpty() && (suffix[0].isDigit() || suffix[0] == '-' || suffix[0] == '.')
    return if (selector) trimmed.substring(0, colon) else trimmed
}

private fun trimBlankEdges(lines: List<String>): List<String> {
    var start = 0
    var end = lines.size
    while (start < end && lines[start].isBlank()) start++
    while (end > start && lines[end - 1].isBlank()) end--
    return lines.subList(start, end)
}

private data class ReadFullBody(val notePaths: List<String>, val lines: List<String>)

private fun stripReadInterpretedNote(text: String): ReadFullBody {
    var lines = text.split('\n')
    if (lines.isNotEmpty() && lines.last().isEmpty()) lines = lines.dropLast(1)
    var firstIndex = 0
    while (firstIndex < lines.size && lines[firstIndex].isBlank()) firstIndex++
    val noteMatch = lines.getOrNull(firstIndex)?.trim()?.let { NOTE_INTERPRETED_PATHS_REGEX.matchEntire(it) }
    val paths = noteMatch?.groupValues?.get(1)
        ?.split(',')
        ?.map { it.trim() }
        ?.filter { it.isNotEmpty() }
        .orEmpty()
    if (noteMatch != null) {
        lines = lines.drop(firstIndex + 1)
        while (lines.isNotEmpty() && lines.first().isBlank()) lines = lines.drop(1)
    }
    return ReadFullBody(paths, lines)
}

private fun splitSectionsBy(
    lines: List<String>,
    headerFor: (String) -> String?,
): List<Pair<String?, List<String>>> {
    val out = ArrayList<Pair<String?, List<String>>>()
    var title: String? = null
    var body = ArrayList<String>()
    fun flush() {
        val trimmed = trimBlankEdges(body)
        if (title != null || trimmed.isNotEmpty()) out += title to trimmed
        body = ArrayList()
    }
    for (line in lines) {
        val header = headerFor(line)
        if (header != null) {
            flush()
            title = header
        } else {
            body += line
        }
    }
    flush()
    return out
}

/** Split multi-file Read full text into `(section path, lines)` pairs.
 *  Strips a leading `Note: interpreted as N paths: ...` notice (without
 *  indexing it as content), splits on explicit `── path ──` separators
 *  when present, else on bare path / `[path#tag]` snapshot header lines
 *  matching the paths listed by the Note, else returns one untitled
 *  section. Pure; unit-tested. */
internal fun splitFullTextSections(text: String): List<Pair<String?, List<String>>> {
    val body = stripReadInterpretedNote(text)
    val separatorSections = if (body.lines.any { FULL_TEXT_SECTION_SEPARATOR_REGEX.matches(it.trim()) }) {
        splitSectionsBy(body.lines) { line ->
            FULL_TEXT_SECTION_SEPARATOR_REGEX.matchEntire(line.trim())?.groupValues?.get(1)?.trim()
        }
    } else {
        emptyList()
    }
    val headerSections = if (separatorSections.isEmpty() && body.notePaths.isNotEmpty()) {
        val targets = body.notePaths.map { raw -> raw to readTargetBasePath(raw) }
        splitSectionsBy(body.lines) { line ->
            val trimmed = line.trim()
            val candidate = SNAPSHOT_LINE_REGEX.matchEntire(trimmed)?.groupValues?.get(1)?.trim() ?: trimmed
            targets.firstOrNull { it.first == candidate || it.second == candidate }?.first
        }.takeIf { sections -> sections.any { it.first != null } }.orEmpty()
    } else {
        emptyList()
    }
    val sections = separatorSections.ifEmpty { headerSections }.map { (title, lines) ->
        val first = lines.firstOrNull()?.trim()
        if (title != null && first != null && SNAPSHOT_LINE_REGEX.matches(first)) {
            title to lines.drop(1)
        } else {
            title to lines
        }
    }
    val single = trimBlankEdges(body.lines)
    return when {
        sections.isNotEmpty() -> sections
        single.isEmpty() -> emptyList()
        else -> listOf(null to single)
    }
}

/** Header title color: pending and italic titles mute; failed and
 *  policy-denied cards keep the monochrome name (`syntax.title`) so
 *  only the leading icon carries the error color. Pure for unit tests. */
internal fun toolTitleColor(
    statusKind: ToolStatusKind,
    titleItalic: Boolean,
    syntax: ToolSyntaxColors,
    pendingColor: Color,
    mutedColor: Color,
): Color = when {
    statusKind == ToolStatusKind.Pending -> pendingColor
    titleItalic -> mutedColor
    else -> syntax.title
}

/** Length of the ` in ` joiner (space + word + space) for italic preview spans. */
private const val IN_JOINER_LEN = 4

/** Header filename emphasis: collapsed preview takes twice the
 *  remaining-width share of the spacer. */
private const val HEADER_PREVIEW_WEIGHT = 2f

/** True inside the flat expanded body of a [UnifiedBlockCard]: output
 *  slots render transparent (no `surfaceContainerHigh` fill over the
 *  nested body rail) unless a caller passes an explicit fill. */
internal val LocalBlockFlatBody = staticCompositionLocalOf { false }

/** Non-button soft-red status badge (digest ×N, collapsed row error):
 *  text stays visible per the icon-only-buttons directive. */
@Composable
@Suppress("FunctionNaming")
internal fun SoftErrorBadge(text: String, modifier: Modifier = Modifier) {
    val spacing = LocalAragentSpacingTokens.current
    Text(
        text = text,
        style = MaterialTheme.typography.labelSmall,
        color = MaterialTheme.colorScheme.onErrorContainer,
        maxLines = 1,
        softWrap = false,
        modifier = modifier
            .background(
                color = MaterialTheme.colorScheme.errorContainer.copy(alpha = AragentAlpha.alpha75),
                shape = RoundedCornerShape(spacing.xs),
            )
            .padding(horizontal = spacing.dense, vertical = spacing.xxs),
    )
}

/** Collapsed error: 2dp strip under the header, excerpt lines.
 *  No visible copy button (Att45 step 1): copying the error lives
 *  only in the header long-press submenu. */
@Composable
@Suppress("FunctionNaming")
private fun InlineErrorExcerpt(
    lines: List<String>,
    modifier: Modifier = Modifier,
) {
    val spacing = LocalAragentSpacingTokens.current
    Column(modifier = modifier.fillMaxWidth()) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(2.dp)
                .background(MaterialTheme.colorScheme.error.copy(alpha = AragentAlpha.alpha75)),
        )
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = spacing.sm, top = spacing.xs, end = spacing.xs),
            verticalArrangement = Arrangement.spacedBy(spacing.xxs),
        ) {
            lines.forEach { line ->
                Text(
                    text = line,
                    style = AragentMono.label,
                    color = MaterialTheme.colorScheme.error,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    softWrap = false,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }
    }
}

/**
 * Shared block-card template for tool cards and the thinking block.
 * One header row (icon + bold title, no colon, + [headerExtra] + fixed
 * facts + the collapsed one-line preview in a weighted box + 48dp
 * chevron; header tap toggles) with the expanded input directly below
 * it — same Meta slot, no divider — and [expandedOutput] below that.
 * Flat model everywhere: a plain column with no outer rounded card;
 * the expanded body is wrapped in a straight nested left rail
 * ([bodyRailColor], 2dp) with ~11dp start padding and no clip.
 * Per-tool differences are the slot lambdas and header params only —
 * no per-tool layouts.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
@Suppress("LongMethod", "CyclomaticComplexMethod", "FunctionNaming", "LongParameterList")
internal fun UnifiedBlockCard(
    borderColor: Color,
    expanded: Boolean,
    onToggle: () -> Unit,
    title: String,
    modifier: Modifier = Modifier,
    bordered: Boolean = true,
    containerFill: Color? = null,
    bodyRailColor: Color? = null,
    compactHeader: Boolean = false,
    onLongClick: (() -> Unit)? = null,
    headerIcon: ImageVector? = null,
    headerIconTint: Color = Color.Unspecified,
    headerSpinner: Boolean = false,
    titleItalic: Boolean = false,
    titleColor: Color = Color.Unspecified,
    headerExtra: @Composable RowScope.() -> Unit = {},
    headerExtraWeighted: Boolean = false,
    factsText: String? = null,
    factsIcon: ImageVector? = null,
    factsColor: Color? = null,
    warningBadge: Int = 0,
    trailingBadge: (@Composable () -> Unit)? = null,
    expandStateDescription: String? = null,
    collapsedInput: (@Composable () -> Unit)? = null,
    expandedInput: (@Composable () -> Unit)? = null,
    expandedOutput: (@Composable () -> Unit)? = null,
) {
    val hasExpandable = collapsedInput != null || expandedInput != null || expandedOutput != null
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    val haptic = LocalHapticFeedback.current
    val toggleWithHaptic: () -> Unit = {
        haptic.performHapticFeedback(HapticFeedbackType.Confirm)
        onToggle()
    }
    val expandDescription = expandStateDescription
        ?: stringResource(if (expanded) R.string.tool_collapse_details else R.string.tool_expand_details)
    // Expanded input folds (instant height + 100ms alpha fade via
    // FoldVisibility) when it differs from the collapsed preview;
    // identical collapsed/expanded rows (edit path row) stay put.
    val foldInput = expandedInput != null && expandedInput !== collapsedInput
    // Italic titles (think/thinking, §1.5) render Normal, not the
    // SemiBold tool-title weight.
    val titleFontWeight = normalizedFontWeight(
        if (titleItalic) FontWeight.Normal else FontWeight.SemiBold,
        systemFontWeightAdjustment(),
    )
    val headerRow: @Composable () -> Unit = {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = if (compactHeader) spacing.xxl else dimens.touchTarget)
                .clip(MaterialTheme.shapes.medium)
                .then(
                    if (hasExpandable) {
                        Modifier.combinedClickable(
                            onClick = toggleWithHaptic,
                            onLongClick = onLongClick,
                            role = Role.Button,
                        )
                    } else {
                        Modifier
                    },
                )
                .semantics { stateDescription = expandDescription },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(spacing.sm),
        ) {
            if (headerSpinner) {
                CircularProgressIndicator(
                    modifier = Modifier.size(dimens.iconSm),
                    color = MaterialTheme.colorScheme.onSurface,
                    strokeWidth = 1.5.dp,
                )
            } else if (headerIcon != null) {
                Icon(
                    imageVector = headerIcon,
                    contentDescription = null,
                    tint = headerIconTint.takeUnless { it == Color.Unspecified }
                        ?: MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(dimens.iconSm),
                )
            }
            val resolvedTitleColor = titleColor.takeUnless { it == Color.Unspecified }
                ?: MaterialTheme.colorScheme.onSurface
            Text(
                text = title,
                style = MaterialTheme.typography.labelMedium.copy(
                    fontWeight = titleFontWeight,
                    fontStyle = if (titleItalic) FontStyle.Italic else FontStyle.Normal,
                    color = resolvedTitleColor,
                ),
                softWrap = false,
                overflow = TextOverflow.Ellipsis,
                maxLines = 1,
            )
            headerExtra()
            // Facts always after the target/command preview (e.g.
            // `Bash python3 … 163ms`): collapsed preview first, then
            // the fixed facts slot, then the chevron.
            if (!expanded && collapsedInput != null) {
                Box(modifier = Modifier.weight(HEADER_PREVIEW_WEIGHT, fill = false)) {
                    collapsedInput.invoke()
                }
            } else if (!headerExtraWeighted) {
                Spacer(modifier = Modifier.weight(1f))
            }
            if (warningBadge > 0) {
                Text(
                    text = "⚠ $warningBadge",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                    softWrap = false,
                    maxLines = 1,
                )
            }
            if (!factsText.isNullOrBlank()) {
                // Stat cluster (`.stat`): icon + text sit as one unit
                // with a tighter gap than the header row's spacedBy.
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
                ) {
                    if (factsIcon != null) {
                        Icon(
                            imageVector = factsIcon,
                            contentDescription = null,
                            tint = factsColor ?: MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(dimens.iconSm),
                        )
                    }
                    Text(
                        text = factsText,
                        style = MaterialTheme.typography.labelMedium,
                        color = factsColor ?: MaterialTheme.colorScheme.onSurfaceVariant,
                        softWrap = false,
                        overflow = TextOverflow.Clip,
                        maxLines = 1,
                    )
                }
            }
            if (trailingBadge != null) {
                trailingBadge.invoke()
            }
            if (hasExpandable) {
                // Chevron carries its own content description; the
                // header row itself only carries stateDescription,
                // so assistive tech does not hear the action twice.
                IconButton(
                    onClick = toggleWithHaptic,
                    modifier = Modifier
                        .size(if (compactHeader) spacing.xxl else dimens.touchTarget)
                        .semantics { contentDescription = expandDescription },
                ) {
                    ChevronGlyph(expanded = expanded)
                }
            }
        }
    }
    Column(
        modifier = modifier
            .fillMaxWidth()
            .then(if (containerFill != null) Modifier.background(containerFill) else Modifier)
            .then(if (bordered) Modifier.border(1.dp, borderColor) else Modifier),
    ) {
        Box(
            modifier = Modifier.padding(
                top = if (compactHeader) 0.dp else spacing.xs,
                bottom = if (compactHeader || expanded) 0.dp else spacing.xs,
            ),
        ) {
            headerRow()
        }
        if (expandedInput != null || expandedOutput != null) {
            // The whole flat body is one fold: it stays composed while
            // collapsing (no snap and no stray padding/rail stub when
            // settled collapsed) and carries the straight nested rail.
            FoldVisibility(visible = expanded) {
                CompositionLocalProvider(LocalBlockFlatBody provides true) {
                    Box(
                        modifier = Modifier
                            .then(
                                if (bodyRailColor != null) {
                                    Modifier.verticalStripeRail(
                                        color = bodyRailColor,
                                        width = 2.dp,
                                        cornerRadius = 0.dp,
                                        verticalInset = 0.dp,
                                    )
                                } else {
                                    Modifier
                                },
                            )
                            .padding(
                                top = spacing.sm,
                                start = if (bodyRailColor != null) 11.dp else 0.dp,
                                end = spacing.xs,
                                bottom = if (bodyRailColor != null) spacing.md else spacing.sm,
                            ),
                    ) {
                        Column {
                            if (foldInput) {
                                expandedInput?.invoke()
                            } else {
                                (expandedInput ?: collapsedInput)?.invoke()
                            }
                            if (expandedInput != null && expandedOutput != null) {
                                Box(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .height(spacing.md),
                                )
                                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                                Box(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .height(spacing.md),
                                )
                            }
                            expandedOutput?.invoke()
                        }
                    }
                }
            }
        }
    }
}

/** Collapsed one-line preview: exactly one line, ellipsized at the
 *  edge (never a glyph cut mid-character). Used for every header-row
 *  preview (tool input, think, thinking). The italic `in` connector
 *  is opt-in per tool ([italicInJoiner]); Bash and generic tools
 *  render plain. */
@Composable
@Suppress("FunctionNaming")
internal fun OneLinePreviewText(
    text: String,
    color: Color,
    modifier: Modifier = Modifier,
    style: TextStyle = AragentMono.label,
    italicInJoiner: Boolean = false,
) {
    val annotated = remember(text, italicInJoiner) {
        if (!italicInJoiner) {
            AnnotatedString(text)
        } else {
            buildAnnotatedString {
                val inIndex = text.indexOf(" in ")
                if (inIndex < 0) {
                    append(text)
                } else {
                    append(text.substring(0, inIndex + 1))
                    withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
                        append("in")
                    }
                    append(text.substring(inIndex + IN_JOINER_LEN))
                }
            }
        }
    }
    Text(
        text = annotated,
        style = style,
        color = color,
        softWrap = false,
        overflow = TextOverflow.Ellipsis,
        maxLines = 1,
        modifier = modifier.fillMaxWidth(),
    )
}

/** One Output slot: [BlockSlot] (Output) + [ScrollableBlockBody]
 *  around arbitrary expanded content (diff, grep groups, todo list,
 *  ask answers, …). The slot paints the tonal `surfaceContainerLowest`
 *  background by default (callers pass [containerFill] transparent
 *  explicitly). No visible copy button (Att45 step 1): copying lives
 *  only in the header long-press submenu and the full-view header. */
@Composable
@Suppress("LongParameterList", "FunctionNaming", "LongMethod")
internal fun OutputBlockSlot(
    modifier: Modifier = Modifier,
    followTail: Boolean = false,
    initialScrollToBottom: Boolean = false,
    nestedScrollGate: Boolean = true,
    containerFill: Color? = null,
    softFollow: Boolean = false,
    stateKey: Any? = null,
    content: @Composable () -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    val slotFill = containerFill ?: MaterialTheme.colorScheme.surfaceContainerLowest
    val fadeColor = if (slotFill == Color.Transparent) {
        MaterialTheme.colorScheme.background
    } else {
        slotFill
    }
    BlockSlot(
        role = BlockRole.Output,
        modifier = modifier.fillMaxWidth(),
        contentPadding = PaddingValues(
            start = spacing.md,
            end = spacing.md,
            top = spacing.md,
            bottom = spacing.md,
        ),
        containerFill = slotFill,
    ) {
        ScrollableBlockBody(
            modifier = Modifier.fillMaxWidth(),
            expanded = true,
            maxHeight = LocalBlockMaxHeight.current,
            initialScrollToBottom = initialScrollToBottom,
            followTail = followTail,
            nestedScrollGate = nestedScrollGate,
            fadeColor = fadeColor,
            softFollow = softFollow,
            stateKey = stateKey,
        ) {
            content()
        }
    }
}

/** Colored diff stats text (`+N/-M`); renders nothing at zero.
 *  [staged] wraps the stats in the prototype staged chip: neutral
 *  surface-low fill, 2dp/6dp asymmetric corners and a 3dp warning
 *  stripe at the start edge. */
@Composable
internal fun DiffStatsText(
    stats: DiffStats,
    modifier: Modifier = Modifier,
    staged: Boolean = false,
) {
    if (stats.added <= 0 && stats.removed <= 0) return
    val syntax = LocalToolSyntaxColors.current
    val text = buildAnnotatedString {
        appendDiffStats(
            stats = stats,
            addedColor = syntax.success,
            removedColor = syntax.error,
            dimColor = syntax.dim,
        )
    }
    if (!staged) {
        Text(
            text = text,
            style = MaterialTheme.typography.labelMedium,
            softWrap = false,
            overflow = TextOverflow.Clip,
            maxLines = 1,
            modifier = modifier,
        )
        return
    }
    val spacing = LocalAragentSpacingTokens.current
    val chipShape = RoundedCornerShape(
        topStart = 2.dp,
        bottomStart = 2.dp,
        topEnd = 6.dp,
        bottomEnd = 6.dp,
    )
    Box(
        modifier = modifier
            .clip(chipShape)
            .background(MaterialTheme.colorScheme.surfaceContainerLow, chipShape)
            .verticalStripeRail(
                color = LocalAragentStripeColors.current.staged,
                width = 3.dp,
                cornerRadius = 2.dp,
            )
            .padding(start = spacing.sm, end = spacing.xs, top = 1.dp, bottom = 1.dp),
    ) {
        Text(
            text = text,
            style = MaterialTheme.typography.labelMedium,
            softWrap = false,
            overflow = TextOverflow.Clip,
            maxLines = 1,
        )
    }
}

/** Path truncated at the START (`…` + tail): measured against the
 *  available width so the filename survives whole whenever it fits;
 *  the [startTruncatePath] char helper is the testable fallback for
 *  degenerate widths. */
@Composable
internal fun StartTruncatingPathText(path: String, modifier: Modifier = Modifier) {
    val style = AragentMono.label
    val color = MaterialTheme.colorScheme.onSurface
    val measurer = rememberTextMeasurer()
    BoxWithConstraints(modifier = modifier.fillMaxWidth()) {
        val maxWidthPx = with(LocalDensity.current) { maxWidth.toPx() }.toInt()
        val shown = remember(path, maxWidthPx, style) {
            if (path.isEmpty() || maxWidthPx <= 0) {
                path
            } else {
                // Measure intrinsically (unbounded): a maxWidth-capped
                // measure would always report <= the cap and hide the
                // overflow. Segment-based start truncation (whole
                // `/`-segments behind one `…`), falling back to
                // middleTruncate when the filename alone overflows so the
                // extension survives.
                fun fits(candidate: String): Boolean =
                    measurer.measure(
                        text = AnnotatedString(candidate),
                        style = style,
                        overflow = TextOverflow.Clip,
                        softWrap = false,
                        maxLines = 1,
                        constraints = Constraints(),
                    ).size.width <= maxWidthPx
                segmentStartTruncateKeepingExtension(path, ::fits)
            }
        }
        Text(
            text = shown,
            style = style,
            color = color,
            softWrap = false,
            overflow = TextOverflow.Clip,
            maxLines = 1,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

/** Colored file-type icon for the diff file-head path (file heads
 *  only; meta-pills keep the monochrome outline sheet). */
@Composable
private fun filePathIcon(path: String, modifier: Modifier = Modifier) {
    if (path.isBlank()) return
    Icon(
        imageVector = fileTypeIcon(path),
        contentDescription = null,
        tint = Color.Unspecified,
        modifier = modifier.size(LocalAragentDimensTokens.current.iconSm),
    )
}

/** Edit file-head row (prototype `.file-head`): file icon + start-truncated
 *  path left, diff stats right. No chevron of its own — the
 *  card header chevron is the only toggle. */
@Composable
@Suppress("FunctionNaming")
internal fun EditPathRow(
    path: String,
    stats: DiffStats,
    modifier: Modifier = Modifier,
    staged: Boolean = false,
    showIcon: Boolean = true,
) {
    Row(
        modifier = modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
    ) {
        if (showIcon) {
            filePathIcon(path)
        }
        StartTruncatingPathText(path = path, modifier = Modifier.weight(1f))
        DiffStatsText(stats = stats, staged = staged)
    }
}

/** Persisted child session id from a task tool result's details (drill-in). */
internal fun ToolRun.childSessionId(): String? = detailsJson?.let { raw ->
    runCatching {
        Json.parseToJsonElement(raw).jsonObject["child_session_id"]?.jsonPrimitive?.content
    }.getOrNull()
}

/** Subagent role label from a task call's `agent_type` argument. */
internal fun ToolRun.taskRoleLabel(): String = args?.let { raw ->
    runCatching {
        Json.parseToJsonElement(raw).jsonObject["agent_type"]?.jsonPrimitive?.content
    }.getOrNull()
} ?: name

/** Non-zero process exit code carried by tool details, if any (used for
 *  the header error pill). */
internal fun ToolRun.errorExitCode(): Int? =
    parseToolJsonObject(detailsJson)?.longFieldOf("exitCode", "exit_code")?.toInt()

@OptIn(ExperimentalFoundationApi::class, ExperimentalLayoutApi::class)
@Composable
fun ToolExecutionCard(
    tool: ToolRun,
    @Suppress("UNUSED_PARAMETER") showTimestamp: Boolean = true,
    /** Legacy turn-stop hook, retained for caller compatibility only:
     *  the card never renders a stop button (the turn-level stop lives
     *  in the chrome/status bar). */
    @Suppress("UNUSED_PARAMETER") onStopTurn: (() -> Unit)? = null,
    /** Legacy list-context flag, retained for caller compatibility:
     *  every tool card now renders the flat expanded-body model (see
     *  [UnifiedBlockCard] `flat`), inside or outside an actions list. */
    @Suppress("UNUSED_PARAMETER") inList: Boolean = false,
) {
    val forcedExpandedToolIds = LocalForcedExpandedToolIds.current
    val openChildSession = LocalOpenChildSession.current
    var expanded by rememberSaveable(tool.id) { mutableStateOf(tool.id in forcedExpandedToolIds) }
    var menuExpanded by rememberSaveable(tool.id) { mutableStateOf(false) }
    var showInputFull by rememberSaveable(tool.id + "-in") { mutableStateOf(false) }
    var showOutputFull by rememberSaveable(tool.id + "-out") { mutableStateOf(false) }
    var showReadFull by rememberSaveable(tool.id + "-read") { mutableStateOf(false) }
    var writeFullPath by rememberSaveable(tool.id + "-writepath") { mutableStateOf<String?>(null) }
    var multiDiffPath by rememberSaveable(tool.id + "-multidiffpath") { mutableStateOf<String?>(null) }
    var showGrepFull by rememberSaveable(tool.id + "-grep") { mutableStateOf(false) }
    var diffDialogPath by rememberSaveable(tool.id + "-diffpath") { mutableStateOf<String?>(null) }
    var showWriteFull by rememberSaveable(tool.id + "-showwritefull") { mutableStateOf(false) }
    var diffGapExpanded by remember(tool.id) { mutableStateOf<Map<Int, Int>>(emptyMap()) }
    // Failed styling keys on the presentation below (error flag or
    // details-derived failure); benign-skip logic stays in
    // [ToolRun.isBenignSkip] only (digest counts).
    val resources = LocalContext.current.resources
    // A digest-built presentation (when this card renders inside a turn
    // digest) is reused verbatim: the digest already parsed this exact
    // tool snapshot with the same labels, so building again would redo
    // the args/details JSON work for an identical result.
    val providedPresentations = LocalToolPresentations.current
    val providedPresentation = providedPresentations[tool.id]
        .takeIf { tool.id.isNotEmpty() }
    val factsLabels = rememberDetailsFactsLabels()
    val customAnswerPrefix = stringResource(R.string.tool_ask_custom_answer)
    val buildFallbackPresentation: () -> ToolPresentation = {
        buildToolPresentation(
            tool,
            grepSkippedLabel = { count -> resources.getQuantityString(R.plurals.tool_grep_skipped_count, count, count) },
            customAnswerLabel = { text -> "$customAnswerPrefix $text" },
            factsLabels = factsLabels,
        )
    }
    val asyncPresentation = providedPresentation == null &&
        toolPresentationPayloadChars(tool) > TOOL_PRESENTATION_ASYNC_MIN_CHARS
    val syncPresentation = remember(
        tool.name,
        tool.args,
        tool.output,
        tool.partialOutput,
        tool.argsPreview,
        tool.running,
        tool.detailsJson,
        tool.isError,
        tool.errorCode,
        tool.editContextBefore,
        tool.editContextAfter,
        providedPresentation,
        customAnswerPrefix,
        factsLabels,
    ) {
        if (asyncPresentation) {
            null
        } else {
            providedPresentation ?: buildToolPresentation(
                tool,
                grepSkippedLabel = { count ->
                    resources.getQuantityString(R.plurals.tool_grep_skipped_count, count, count)
                },
                customAnswerLabel = { text -> "$customAnswerPrefix $text" },
                factsLabels = factsLabels,
            )
        }
    }
    var lastPresentation by remember(tool.id) { mutableStateOf<ToolPresentation?>(null) }
    val asyncState = produceState<ToolPresentation?>(
        initialValue = syncPresentation,
        tool.id,
        tool.name,
        tool.args,
        tool.output,
        tool.partialOutput,
        tool.argsPreview,
        tool.running,
        tool.detailsJson,
        tool.isError,
        tool.errorCode,
        tool.editContextBefore,
        tool.editContextAfter,
        providedPresentation,
        customAnswerPrefix,
        factsLabels,
    ) {
        if (asyncPresentation) {
            value = withContext(Dispatchers.Default) { buildFallbackPresentation() }
        }
    }
    val readyPresentation = if (asyncPresentation) asyncState.value else syncPresentation
    val presentation = readyPresentation ?: lastPresentation ?: fallbackToolPresentation(tool)
    LaunchedEffect(readyPresentation) {
        if (readyPresentation != null) lastPresentation = readyPresentation
    }
    val denied = tool.isDenied()
    // A policy denial is not a tool failure: no red border/error fill,
    // while the refusal reason still renders in the error color below.
    val failed = (tool.isError || presentation.detailsFailed) && !denied
    val showErrorBadge = failed && !tool.isBenignSkip()
    val canonicalToolName = presentation.canonicalToolName.ifBlank { tool.name.lowercase() }
    // Report expansion synchronously from the toggle (before the
    // card relayouts) so the feed anchor captures the pre-toggle
    // item offsets; a post-layout effect re-anchored to the shrunken
    // position and shifted the viewport by the card height. A
    // mount-only sync (keyed by tool.id, not `expanded`) still heals
    // stale parent hoisted sets after session switches.
    val expansionReporter = LocalToolExpansionReporter.current
    LaunchedEffect(tool.id) {
        expansionReporter?.invoke(tool.id, expanded)
    }
    val syntax = LocalToolSyntaxColors.current
    val spacing = LocalAragentSpacingTokens.current
    val clipboard = LocalClipboardManager.current
    val haptic = LocalHapticFeedback.current
    val context = LocalContext.current
    val copiedLabel = stringResource(R.string.tool_copied)
    fun copyText(text: String, onDone: () -> Unit) {
        clipboard.setText(AnnotatedString(text))
        haptic.performHapticFeedback(HapticFeedbackType.Confirm)
        Toast.makeText(context, copiedLabel, Toast.LENGTH_SHORT).show()
        onDone()
    }
    val spec = ToolRendererRegistry.specFor(canonicalToolName)
    val displayName = presentation.headerName.removeSuffix(":")
        .ifBlank { toolDisplayName(canonicalToolName) }
    val isRead = spec.bodyKind == ToolBodyKind.Read
    val isTodo = spec.bodyKind == ToolBodyKind.Todo
    val isAsk = spec.bodyKind == ToolBodyKind.Ask
    val isEditFamily = spec.bodyKind == ToolBodyKind.DiffEdit || spec.bodyKind == ToolBodyKind.AstEdit
    val useMultiEdit = presentation.editFiles.size > 1 ||
        (spec.bodyKind == ToolBodyKind.AstEdit && presentation.editFiles.isNotEmpty())
    val isWriteCard = canonicalToolName == "write" &&
        presentation.xdDevice != XdDevice.Reject
    val isWriteMulti = isWriteCard && presentation.writeFiles.size > 1
    val isSingleWrite = isWriteCard && !isWriteMulti
    val singleWritePath = presentation.writeFiles.firstOrNull()?.path
        ?.takeIf { it.isNotBlank() }
        ?: presentation.collapsedInput.trim()
    val writeContent = presentation.argsText.ifBlank { presentation.primaryText }.takeIf { it.isNotBlank() }
    val singleEditPath = if (canonicalToolName == "ast_edit") {
        presentation.targetLine.ifBlank { presentation.collapsedInput }
    } else {
        presentation.collapsedInput.ifBlank {
            presentation.targetLine.substringBefore("; ").substringBefore(" (+").trim()
        }
    }
    val isCommandOutput = spec.commandMode != ToolCommandMode.None
    val collapsedText = collapsedContainerText(canonicalToolName, presentation)
        .let { if (isCommandOutput) stripCommandPseudoPrompt(it) else it }
    val expandedText = expandedInputText(canonicalToolName, presentation)
        .let { if (isCommandOutput) stripCommandPseudoPrompt(it) else it }
    // Write/eval code renders verbatim mono (never the proportional
    // markdown path); think renders plain italic text.
    val inputMarkdown = payloadUsesMarkdown(
        canonicalToolName = canonicalToolName,
        spec = spec,
        expandedText = expandedText,
        argsText = presentation.argsText,
    )
    // No trailing colon after the tool name (Write/xd resolve alike).
    val headerTitle = presentation.headerName.removeSuffix(":").ifBlank { displayName }
    val readTargetLines = remember(presentation.readTargets, presentation.readBodyLine) {
        presentation.readTargets.ifEmpty {
            listOfNotNull(presentation.readBodyLine.takeIf { it.isNotBlank() })
        }
    }
    // Pre-diff preamble (ast_edit staging prose etc.): the diff
    // rendering itself is deduped out of primaryText by presentation.
    val preDiffText = remember(isEditFamily, presentation.diffLines, presentation.primaryText) {
        if (isEditFamily && !presentation.diffLines.isNullOrEmpty()) {
            val diffRendering = presentation.diffLines.orEmpty().joinToString("\n") { line ->
                val num = line.number?.let { "$it|" } ?: ""
                when (line.kind) {
                    DiffKind.Added -> "+$num${line.text}"
                    DiffKind.Removed -> "-$num${line.text}"
                    DiffKind.Context -> " $num${line.text}"
                }
            }
            presentation.primaryText.takeIf { it.isNotBlank() && it != diffRendering }
        } else {
            null
        }
    }
    val errorText = if (failed || denied) {
        presentation.outputText.ifBlank { presentation.primaryText }
    } else {
        ""
    }
    val errorExcerptSource = if (showErrorBadge && !expanded) errorText.ifBlank { tool.output } else ""
    val collapsedErrorLines = remember(errorExcerptSource) {
        errorExcerptLines(errorExcerptSource)
    }
    // Ask renders ONE read-only card: [ToolPresentation.primaryText]
    // already carries questions + hints + marked selected options +
    // the custom-answer line (see askCardText); the raw engine
    // output and the numbered answers are never rendered as
    // separate containers. Hint lines render muted.
    val askHintSet = remember(presentation.askHints) { presentation.askHints.toSet() }
    val webSources = presentation.sources
    val readErrorLines = remember(presentation.primaryText, readTargetLines) {
        val targetSet = readTargetLines.toSet()
        presentation.primaryText.lines()
            .map { it.trim() }
            .filter { it.isNotBlank() && it !in targetSet &&
                (it.contains("Could not read", ignoreCase = true) || it.startsWith("Error:", ignoreCase = true))
            }
            .distinct()
    }
    val readSections = remember(presentation.primaryText, readTargetLines) {
        if (readTargetLines.size > 1) splitFullTextSections(presentation.primaryText) else emptyList()
    }
    val readFileEntries = remember(readTargetLines, readSections) {
        readTargetLines.mapIndexed { index, target ->
            val exact = readSections.firstOrNull { (title, _) -> title == target }
                ?: readSections.firstOrNull { (title, _) ->
                    title != null && readTargetBasePath(title) == readTargetBasePath(target)
                }
                ?: readSections.getOrNull(index)
            ReadFileSection(target = target, lines = exact?.second.orEmpty())
        }
    }
    val hasReadSections = isRead && readTargetLines.size > 1 &&
        readSections.any { it.first != null } && readFileEntries.any { it.lines.isNotEmpty() }
    val isMultiEdit = useMultiEdit && presentation.editFiles.size > 1
    val isMultiGrep = presentation.grepGroups.size > 1
    val hasMultiFiles = hasReadSections || isWriteMulti || isMultiEdit || isMultiGrep
    var expandedMultiFiles by rememberSaveable(
        tool.id + "-multifiles",
        stateSaver = listSaver<Set<Int>, Int>(save = { it.toList() }, restore = { it.toSet() }),
    ) { mutableStateOf<Set<Int>>(emptySet()) }
    val toggleMultiFile: (Int) -> Unit = { index ->
        expandedMultiFiles = if (index in expandedMultiFiles) {
            expandedMultiFiles - index
        } else {
            expandedMultiFiles + index
        }
    }
    fun readTargetLength(target: String): Int? = readSections.firstOrNull { (title, _) ->
        title == target || (title != null && readTargetBasePath(title) == readTargetBasePath(target))
    }?.second?.size
    val grepFullText = remember(presentation.grepGroups, presentation.grepTrailer) {
        buildString {
            presentation.grepGroups.forEach { group ->
                if (group.file.isNotBlank()) append("${group.file} (${group.matches.size})\n")
                group.matches.forEach { match -> append("${match.lineNo}${match.marker} ${match.text}\n") }
            }
            presentation.grepTrailer.forEach { line -> append("$line\n") }
        }.trimEnd()
    }
    val outputFullText = when {
        denied -> errorText
        isAsk -> presentation.primaryText
        failed -> errorText
        presentation.grepGroups.isNotEmpty() -> grepFullText
        else -> presentation.primaryText.ifBlank { presentation.outputText }
    }
    val menuInputText = remember(tool.args, presentation.inputText) {
        presentation.inputText.ifBlank { tool.args }
    }
    val menuOutputText = remember(
        tool.running,
        tool.partialOutput,
        tool.output,
        outputFullText,
    ) {
        toolOutputCopyText(
            running = tool.running,
            partialOutput = tool.partialOutput,
            output = tool.output,
            fallback = outputFullText,
        )
    }
    // Long-press submenu copy source for the error (Att45 step 1:
    // the only copy surface besides the full-view header). Prefers
    // the rendered error text; falls back to raw tool output.
    val menuErrorText = remember(failed, denied, errorText, tool.output) {
        if (failed || denied) {
            errorText.ifBlank { tool.output }
        } else {
            ""
        }
    }
    val hasOutput = (when {
        denied -> errorText.isNotBlank()
        isAsk -> presentation.primaryText.isNotBlank()
        failed -> errorText.isNotBlank()
        isWriteMulti -> presentation.writeFiles.isNotEmpty()
        useMultiEdit -> presentation.editFiles.isNotEmpty() || preDiffText != null
        // Write cards never render a diff (plain content only,
        // incl. xd resolve applied paths / non-expandable).
        !isWriteCard && !presentation.diffLines.isNullOrEmpty() -> true
        presentation.grepGroups.isNotEmpty() -> true
        isRead -> readTargetLines.isNotEmpty() || readErrorLines.isNotEmpty() || presentation.primaryText.isNotBlank()
        isSingleWrite -> writeContent != null
        webSources.isNotEmpty() -> true
        presentation.primaryText.isNotEmpty() -> true
        preDiffText != null -> true
        else -> false
    }) || presentation.images.isNotEmpty() || tool.truncated
    val outputTitle = displayName
    val overallLineNumbers = remember(presentation.diffLines) { diffLineNumbers(presentation.diffLines.orEmpty()) }
    val metaPills: List<MetaPillSegment> = remember(
        tool.id,
        tool.name,
        tool.args,
        tool.argsPreview,
        tool.output,
        tool.partialOutput,
        tool.running,
        tool.detailsJson,
        tool.isError,
        tool.errorCode,
        tool.durationMs,
        tool.truncated,
        presentation,
        failed,
    ) {
        if (failed) {
            listOfNotNull(
                errorPillSegment(
                    message = errorText.ifBlank { "failed" },
                    exitCode = tool.errorExitCode(),
                ),
            )
        } else {
            toolMetaPills(tool, presentation)
        }
    }
    val taskProgress = if (canonicalToolName == "task" && tool.running) {
        tool.partialOutput.ifBlank { presentation.outputText }
    } else {
        null
    }
    val readHeaderPaths = readTargetLines.map(::toolReadTargetPath)
    // Header input uses the per-tool collapsed preview
    // (collapsedContainerText: first command line for command tools,
    // collapsed target otherwise); multi-file families use
    // `<first> +<N-1>`.
    val collapsedHeaderInput: String? = when {
        isAsk || isTodo -> null
        isRead -> collapsedReadHeader(readHeaderPaths)
        isWriteMulti -> collapsedReadHeader(presentation.writeFiles.map { it.path })
        useMultiEdit -> collapsedReadHeader(presentation.editFiles.map { it.path })
        isEditFamily && !useMultiEdit -> singleEditPath
        isWriteCard && isSingleWrite -> singleWritePath
        collapsedText.isNotBlank() -> collapsedText
        else -> null
    }
    val headerInputPolicy = toolInputTruncation(canonicalToolName)
    // Expanded input below the header: full per-tool expanded input
    // (expandedInputText), never a repeated one-line header preview.
    val expandedInputLabel: String? = when {
        isAsk || isTodo -> null
        isRead -> if (readTargetLines.size > 1) {
            expandedText.takeIf { it.isNotBlank() } ?: collapsedHeaderInput
        } else {
            expandedText.takeIf { it.isNotBlank() } ?: readHeaderPaths.firstOrNull()
        }
        isEditFamily && !useMultiEdit -> singleEditPath
        isWriteCard && isSingleWrite -> singleWritePath
        isWriteMulti -> presentation.writeFiles.firstOrNull()?.path ?: expandedText
        useMultiEdit -> presentation.editFiles.firstOrNull()?.path ?: expandedText
        expandedText.isNotBlank() -> expandedText
        else -> collapsedText.takeIf { it.isNotBlank() }
    }
    var readFullTab by rememberSaveable(tool.id + "-readtab") { mutableStateOf(0) }
    var outputOverflowMeasured by remember(tool.id) { mutableStateOf(false) }
    val inputContent: (@Composable () -> Unit)? = if (hasMultiFiles) {
        ({
            Column(modifier = Modifier.fillMaxWidth()) {
                when {
                    hasReadSections -> readFileEntries.forEachIndexed { index, item ->
                        val displayPath = toolReadTargetPath(item.target)
                            .withoutWorkspaceRoot(LocalWorkspaceRoot.current)
                        val range = toolReadTargetRange(item.target)
                        multiFileInputRow(
                            row = MultiFileRow(
                                path = displayPath,
                                range = range,
                                countLabel = item.lines.takeIf { it.isNotEmpty() }
                                    ?.let { lineCountLabel(it.size) },
                            ),
                            expanded = index in expandedMultiFiles,
                            onToggle = { toggleMultiFile(index) },
                        )
                    }
                    isWriteMulti -> presentation.writeFiles.forEachIndexed { index, file ->
                        val displayPath = file.path
                            .withoutWorkspaceRoot(LocalWorkspaceRoot.current)
                        multiFileInputRow(
                            row = MultiFileRow(
                                path = displayPath,
                                countLabel = splitVerbatimLines(file.content)
                                    .takeIf { it.isNotEmpty() }
                                    ?.let { lineCountLabel(it.size) },
                            ),
                            expanded = index in expandedMultiFiles,
                            onToggle = { toggleMultiFile(index) },
                        )
                    }
                    isMultiEdit -> presentation.editFiles.forEachIndexed { index, file ->
                        val displayPath = file.path
                            .withoutWorkspaceRoot(LocalWorkspaceRoot.current)
                        multiFileInputRow(
                            row = MultiFileRow(
                                path = displayPath,
                                countLabel = formatDiffStats(file.stats),
                            ),
                            expanded = index in expandedMultiFiles,
                            onToggle = { toggleMultiFile(index) },
                        )
                    }
                    isMultiGrep -> presentation.grepGroups.forEachIndexed { index, group ->
                        val displayPath = group.file
                            .withoutWorkspaceRoot(LocalWorkspaceRoot.current)
                        multiFileInputRow(
                            row = MultiFileRow(
                                path = displayPath,
                                countLabel = lineCountLabel(group.matches.size),
                            ),
                            expanded = index in expandedMultiFiles,
                            onToggle = { toggleMultiFile(index) },
                        )
                    }
                }
            }
        })
    } else when {
        expandedInputLabel.isNullOrBlank() -> null
        isEditFamily || isWriteCard || isRead -> ({
            Text(
                text = expandedInputLabel,
                style = AragentMono.label,
                color = MaterialTheme.colorScheme.onSurface,
                softWrap = true,
                modifier = Modifier.fillMaxWidth(),
            )
        })
        expandedText.isNotBlank() && inputMarkdown -> ({
            MarkdownText(
                text = expandedText,
                modifier = Modifier.fillMaxWidth(),
                selectable = false,
            )
        })
        expandedText.isNotBlank() -> ({
            val inputLanguage = when (canonicalToolName) {
                "bash", "shell" -> "Bash"
                "eval" -> "Python"
                else -> null
            }
            if (inputLanguage != null) {
                val palette = rememberSyntaxPalette()
                val highlightedInput by produceState(
                    initialValue = AnnotatedString(expandedText),
                    expandedText,
                    inputLanguage,
                    palette,
                ) {
                    value = SyntaxHighlighter.highlight(expandedText, inputLanguage, palette)
                }
                Text(
                    text = highlightedInput,
                    style = AragentMono.label.copy(
                        fontStyle = if (spec.titleItalic) FontStyle.Italic else FontStyle.Normal,
                    ),
                    color = MaterialTheme.colorScheme.onSurface,
                    softWrap = true,
                    modifier = Modifier.fillMaxWidth(),
                )
            } else {
                Text(
                    text = expandedText,
                    style = AragentMono.label.copy(
                        fontStyle = if (spec.titleItalic) FontStyle.Italic else FontStyle.Normal,
                    ),
                    color = MaterialTheme.colorScheme.onSurface,
                    softWrap = true,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        })
        else -> null
    }
    val expandedOutputContent: @Composable (Boolean) -> Unit = { wrap ->
        if (hasMultiFiles && expandedMultiFiles.isEmpty()) {
            // Multi-file tools keep the output compartment closed until
            // at least one file row is expanded.
        } else if (!hasOutput) {
            // Owner plan: empty body + warnings renders warnings
            // directly, no "No output" placeholder + divider.
            if (presentation.warnings.lines.isNotEmpty() && !tool.running) {
                Text(
                    text = presentation.warnings.lines.joinToString("\n"),
                    style = AragentMono.label,
                    color = syntax.output,
                    softWrap = wrap,
                    modifier = Modifier.fillMaxWidth(),
                )
            } else {
                Text(
                    text = stringResource(
                        when {
                            isAskBodyCancelled(tool) -> R.string.tool_no_output_cancelled
                            tool.running && isRead -> R.string.tool_no_output_read
                            tool.running -> R.string.tool_no_output_running
                            canonicalToolName == "grep" ||
                                canonicalToolName == "ast_grep" -> R.string.tool_no_output_grep
                            else -> R.string.tool_no_output
                        },
                    ),
                    style = AragentMono.label.copy(fontStyle = FontStyle.Italic),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    softWrap = wrap,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        } else {
            when {
                denied -> {
                    Text(
                        text = errorText.ifEmpty { " " },
                        style = AragentMono.label,
                        color = MaterialTheme.colorScheme.error,
                        softWrap = wrap,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                isAsk -> {
                    Column(
                        modifier = Modifier.fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(spacing.xs),
                    ) {
                        val selected = askSelectedOptionTexts(presentation)
                        presentation.primaryText.lines()
                            .filter { it.isNotBlank() }
                            .forEach { line ->
                                val isSelected = line.trim().trimStart('✓', '○', '-', '•', ' ').trim() in selected
                                Box(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .then(
                                            if (isSelected) {
                                                Modifier
                                                    .clip(RoundedCornerShape(6.dp))
                                                    .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                                                    .padding(vertical = spacing.xxs)
                                            } else {
                                                Modifier
                                            },
                                        ),
                                ) {
                                    Text(
                                        text = line,
                                        style = AragentMono.label.copy(
                                            fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                                            color = if (line in askHintSet) {
                                                syntax.meta
                                            } else {
                                                MaterialTheme.colorScheme.onSurface
                                            },
                                        ),
                                        softWrap = wrap,
                                        modifier = Modifier.fillMaxWidth(),
                                    )
                                }
                            }
                    }
                }
                failed && !hasReadSections -> {
                    Text(
                        text = errorText.ifEmpty { " " },
                        style = AragentMono.label,
                        color = syntax.error,
                        softWrap = wrap,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                useMultiEdit -> {
                    if (preDiffText != null) {
                        Text(
                            text = preDiffText,
                            style = AragentMono.label,
                            color = syntax.output,
                            softWrap = wrap,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                    val visibleEditFiles = presentation.editFiles.withIndex()
                        .filter { !isMultiEdit || it.index in expandedMultiFiles }
                    visibleEditFiles.forEachIndexed { visibleIndex, entry ->
                        val file = entry.value
                        val fileLines = file.diffLines
                        val fileLineNumbers = remember(fileLines) { diffLineNumbers(fileLines.orEmpty()) }
                        if (visibleIndex > 0) {
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(spacing.md),
                            )
                            HorizontalDivider(
                                color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50),
                                thickness = 1.dp,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(spacing.sm),
                            )
                        }
                        Column(modifier = Modifier.fillMaxWidth()) {
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(vertical = spacing.xs),
                            ) {
                                EditPathRow(
                                    path = file.path,
                                    stats = file.stats,
                                    staged = showsStagedDiffChip(presentation.isStaged, file.stats),
                                )
                            }
                            if (!fileLines.isNullOrEmpty()) {
                                val fileDiff = fileLines.orEmpty()
                                val visibleFileLines = remember(fileDiff) {
                                    fileDiff.take(EXPANDED_LINE_CAP)
                                }
                                CompositionLocalProvider(LocalDiffLanguage provides file.path) {
                                    DiffLinesView(
                                        lines = visibleFileLines,
                                        foldContext = !tool.running,
                                        softWrap = wrap,
                                        lineNumbers = fileLineNumbers,
                                    )
                                }
                                if (fileDiff.size > EXPANDED_LINE_CAP) {
                                    TruncatedFooter(
                                        label = stringResource(
                                            R.string.tool_truncated_more_lines,
                                            fileDiff.size - EXPANDED_LINE_CAP,
                                            EXPANDED_LINE_CAP,
                                            fileDiff.size,
                                        ),
                                        onOpen = { multiDiffPath = file.path },
                                    )
                                }
                            }
                        }
                    }
                }
                !isWriteCard && !presentation.diffLines.isNullOrEmpty() -> {
                    if (preDiffText != null) {
                        Text(
                            text = preDiffText,
                            style = AragentMono.label,
                            color = syntax.output,
                            softWrap = wrap,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                    val diffLines = presentation.diffLines.orEmpty()
                    val visibleDiffLines = remember(diffLines) {
                        diffLines.take(EXPANDED_LINE_CAP)
                    }
                    CompositionLocalProvider(LocalDiffLanguage provides singleEditPath) {
                        DiffLinesView(
                            lines = visibleDiffLines,
                            foldContext = !tool.running,
                            gapExpanded = diffGapExpanded,
                            onGapExpanded = { index ->
                                diffGapExpanded = diffGapExpanded +
                                    (index to ((diffGapExpanded[index] ?: 0) + DIFF_GAP_EXPAND_STEP))
                            },
                            softWrap = wrap,
                            lineNumbers = overallLineNumbers,
                        )
                    }
                    if (diffLines.size > EXPANDED_LINE_CAP) {
                        TruncatedFooter(
                            label = stringResource(
                                R.string.tool_truncated_more_lines,
                                diffLines.size - EXPANDED_LINE_CAP,
                                EXPANDED_LINE_CAP,
                                diffLines.size,
                            ),
                            onOpen = { diffDialogPath = singleEditPath },
                        )
                    }
                }
                presentation.grepGroups.isNotEmpty() -> {
                    val shownGrepGroups = if (isMultiGrep) {
                        presentation.grepGroups.withIndex()
                            .filter { it.index in expandedMultiFiles }
                            .map { it.value }
                    } else {
                        presentation.grepGroups
                    }
                    Column(modifier = if (wrap) Modifier.fillMaxWidth() else Modifier) {
                        if (isMultiGrep) {
                            shownGrepGroups.forEachIndexed { groupIndex, group ->
                                key(group.file) {
                                    GrepGroupsView(
                                        groups = listOf(group),
                                        trailer = if (groupIndex == shownGrepGroups.lastIndex) {
                                            presentation.grepTrailer
                                        } else {
                                            emptyList()
                                        },
                                        query = presentation.grepQuery,
                                        color = syntax.output,
                                        searchPath = presentation.grepPath,
                                        wrap = wrap,
                                    )
                                }
                            }
                        } else {
                            GrepGroupsView(
                                groups = shownGrepGroups,
                                trailer = presentation.grepTrailer,
                                query = presentation.grepQuery,
                                color = syntax.output,
                                searchPath = presentation.grepPath,
                                wrap = wrap,
                            )
                        }
                        val totalMatches = presentation.grepGroups.sumOf { it.matches.size }
                        if (totalMatches > TOOL_INLINE_MATCH_CAP) {
                            TruncatedFooter(
                                label = stringResource(
                                    R.string.tool_truncated_more_matches,
                                    totalMatches - TOOL_INLINE_MATCH_CAP,
                                    TOOL_INLINE_MATCH_CAP,
                                    totalMatches,
                                ),
                                onOpen = {
                                    if (presentation.grepGroups.size > 1) {
                                        showGrepFull = true
                                    } else {
                                        showOutputFull = true
                                    }
                                },
                            )
                        }
                    }
                }
                hasReadSections -> {
                    Column(modifier = Modifier.fillMaxWidth()) {
                        readFileEntries.forEachIndexed { index, item ->
                            if (index !in expandedMultiFiles) return@forEachIndexed
                            val showSeparator = (0 until index).any { it in expandedMultiFiles }
                            key(index) {
                                multiReadFileOutput(
                                    item = item,
                                    wrap = wrap,
                                    showSeparator = showSeparator,
                                    onOpenFull = {
                                        readFullTab = readFullViewTabIndex(readSections, item.target)
                                        showReadFull = true
                                    },
                                )
                            }
                        }
                    }
                }
                isRead && readTargetLines.size > 1 -> {
                    Column(modifier = Modifier.fillMaxWidth()) {
                        readTargetLines.forEach { line ->
                            val length = readTargetLength(line)
                            val rawPath = toolReadTargetPath(line)
                            val range = toolReadTargetRange(line)
                            val displayPath = rawPath.withoutWorkspaceRoot(LocalWorkspaceRoot.current)
                            // 44dp rows, 18dp icons, bare ranges, muted `›`.
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = 44.dp)
                                    .clickable {
                                        readFullTab = readFullViewTabIndex(readSections, line)
                                        showReadFull = true
                                    }
                                    .padding(vertical = spacing.xs),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(spacing.sm),
                            ) {
                                Icon(
                                    imageVector = fileTypeIcon(displayPath),
                                    contentDescription = null,
                                    tint = Color.Unspecified,
                                    modifier = Modifier.size(18.dp),
                                )
                                StartTruncatingPathText(
                                    path = displayPath,
                                    modifier = Modifier.weight(1f),
                                )
                                if (range != null) {
                                    Text(
                                        text = range,
                                        style = AragentMono.label.tnum,
                                        color = syntax.meta,
                                        softWrap = false,
                                        maxLines = 1,
                                    )
                                }
                                if (length != null) {
                                    AragentPill(text = lineCountLabel(length))
                                }
                                Text(
                                    text = "›",
                                    style = MaterialTheme.typography.labelLarge,
                                    color = syntax.meta,
                                    softWrap = false,
                                    maxLines = 1,
                                )
                            }
                        }
                        readErrorLines.forEach { line ->
                            Text(
                                text = line,
                                style = AragentMono.label,
                                color = syntax.error,
                                softWrap = true,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(top = spacing.xs),
                            )
                        }
                    }
                }
                isRead -> {
                    val readBodyText = presentation.primaryText
                    val readLines = remember(readBodyText) { splitVerbatimLines(readBodyText) }
                    val readFirstTarget = readTargetLines.firstOrNull()
                    val startLine = remember(readFirstTarget) {
                        toolReadStartLine(toolReadTargetRange(readFirstTarget.orEmpty()))
                    }
                    val readGutterWidth =
                        rememberLineNumberGutterWidth(startLine + readLines.size - 1)
                    // Outline bodies carry own ranges: hide the gutter.
                    val hideReadGutter = readShouldHideGutter(readFirstTarget, readLines)
                    val readHighlighted = rememberHighlightedLines(
                        code = readBodyText,
                        language = readFirstTarget.orEmpty(),
                    )
                    val visibleReadLines = remember(readLines) {
                        readLines.take(EXPANDED_LINE_CAP)
                    }
                    Column(modifier = Modifier.fillMaxWidth()) {
                        if (readBodyText.isNotBlank()) {
                            visibleReadLines.forEachIndexed { lineIndex, line ->
                                ToolGutterLine(
                                    number = (startLine + lineIndex).toString(),
                                    text = line,
                                    gutterWidth = readGutterWidth,
                                    wrap = wrap,
                                    color = syntax.output,
                                    highlighted = readHighlighted.getOrNull(lineIndex),
                                    showGutter = !hideReadGutter,
                                )
                            }
                        }
                        readErrorLines.forEach { line ->
                            Text(
                                text = line,
                                style = AragentMono.label,
                                color = syntax.error,
                                softWrap = true,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(top = spacing.xs),
                            )
                        }
                        if (readLines.size > EXPANDED_LINE_CAP) {
                            TruncatedFooter(
                                label = stringResource(
                                    R.string.tool_truncated_more_lines,
                                    readLines.size - EXPANDED_LINE_CAP,
                                    EXPANDED_LINE_CAP,
                                    readLines.size,
                                ),
                                onOpen = {
                                    readFullTab = 0
                                    showReadFull = true
                                },
                            )
                        }
                    }
                }
                isTodo -> {
                    TodoBodyView(
                        presentation = presentation,
                        color = syntax.output,
                        dialogTitle = outputTitle,
                    )
                }
                isWriteMulti -> {
                    val visibleWriteFiles = presentation.writeFiles.withIndex()
                        .filter { it.index in expandedMultiFiles }
                    Column(modifier = Modifier.fillMaxWidth()) {
                        visibleWriteFiles.forEachIndexed { visibleIndex, entry ->
                            val fileIndex = entry.index
                            val file = entry.value
                            if (visibleIndex > 0) {
                                Box(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .height(spacing.md),
                                )
                                HorizontalDivider(
                                    color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50),
                                    thickness = 1.dp,
                                    modifier = Modifier.fillMaxWidth(),
                                )
                                Box(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .height(spacing.sm),
                                )
                            }
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(vertical = spacing.xs),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(spacing.sm),
                            ) {
                                Icon(
                                    imageVector = fileTypeIcon(file.path),
                                    contentDescription = null,
                                    tint = Color.Unspecified,
                                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                                )
                                StartTruncatingPathText(
                                    path = file.path,
                                    modifier = Modifier.weight(1f),
                                )
                            }
                            val writeLines = remember(file.content) { splitVerbatimLines(file.content) }
                            val gutterWidth = rememberLineNumberGutterWidth(writeLines.size)
                            val writeHighlighted = key(fileIndex) {
                                rememberHighlightedLines(code = file.content, language = file.path)
                            }
                            val visibleWriteLines = remember(writeLines) {
                                writeLines.take(EXPANDED_LINE_CAP)
                            }
                            visibleWriteLines.forEachIndexed { index, line ->
                                ToolGutterLine(
                                    number = (index + 1).toString(),
                                    text = line,
                                    gutterWidth = gutterWidth,
                                    wrap = wrap,
                                    color = syntax.output,
                                    highlighted = writeHighlighted.getOrNull(index),
                                )
                            }
                            if (writeLines.size > EXPANDED_LINE_CAP) {
                                TruncatedFooter(
                                    label = stringResource(
                                        R.string.tool_truncated_more_lines,
                                        writeLines.size - EXPANDED_LINE_CAP,
                                        EXPANDED_LINE_CAP,
                                        writeLines.size,
                                    ),
                                    onOpen = { writeFullPath = file.path },
                                )
                            }
                        }
                    }
                }
                isSingleWrite && writeContent != null -> {
                    val content = writeContent
                    val writeLines = remember(content) { splitVerbatimLines(content) }
                    val gutterWidth = rememberLineNumberGutterWidth(writeLines.size)
                    val writeHighlighted = rememberHighlightedLines(
                        code = content,
                        language = singleWritePath.orEmpty(),
                    )
                    val visibleWriteLines = remember(writeLines) {
                        writeLines.take(EXPANDED_LINE_CAP)
                    }
                    Column(modifier = Modifier.fillMaxWidth()) {
                        visibleWriteLines.forEachIndexed { index, line ->
                            ToolGutterLine(
                                number = (index + 1).toString(),
                                text = line,
                                gutterWidth = gutterWidth,
                                wrap = wrap,
                                color = syntax.output,
                                highlighted = writeHighlighted.getOrNull(index),
                            )
                        }
                        if (writeLines.size > EXPANDED_LINE_CAP) {
                            TruncatedFooter(
                                label = stringResource(
                                    R.string.tool_truncated_more_lines,
                                    writeLines.size - EXPANDED_LINE_CAP,
                                    EXPANDED_LINE_CAP,
                                    writeLines.size,
                                ),
                                onOpen = { showWriteFull = true },
                            )
                        }
                    }
                }
                webSources.isNotEmpty() -> {
                    Column(
                        modifier = Modifier.fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(spacing.sm),
                    ) {
                        webSources.forEach { source ->
                            Column(
                                modifier = Modifier.fillMaxWidth(),
                                verticalArrangement = Arrangement.spacedBy(spacing.xxs),
                            ) {
                                val title = source.title.ifBlank { source.url }
                                if (title.isNotBlank() && title != source.url) {
                                    Text(
                                        text = title,
                                        style = MaterialTheme.typography.labelMedium,
                                        color = MaterialTheme.colorScheme.onSurface,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.fillMaxWidth(),
                                    )
                                }
                                if (source.url.isNotBlank()) {
                                    Text(
                                        text = source.url,
                                        style = AragentMono.label,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.fillMaxWidth(),
                                    )
                                }
                            }
                        }
                    }
                }
                canonicalToolName == "glob" && presentation.primaryText.isNotBlank() -> {
                    // pr-d Glob: paths as one compact flow, each path
                    // wrapping whole (never split mid-path), instead
                    // of one path per line. No per-token width cap: a
                    // cap would clip long paths in both wrap modes.
                    // The no-files sentinel is a status sentence, not
                    // a path — rendered as ordinary wrap-aware text.
                    val lines = remember(presentation.primaryText) {
                        splitVerbatimLines(presentation.primaryText)
                            .map { it.trim() }
                            .filter { it.isNotEmpty() }
                    }
                    val paths = lines.filter { it != "No files found matching pattern" }
                    // Bounded: first 60 paths + marker.
                    val visiblePaths = globVisiblePaths(paths)
                    Column(modifier = Modifier.fillMaxWidth()) {
                        FlowRow(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(spacing.sm),
                            verticalArrangement = Arrangement.spacedBy(spacing.xxs),
                        ) {
                            visiblePaths.paths.forEach { path ->
                                Text(
                                    text = path,
                                    style = AragentMono.label,
                                    color = syntax.output,
                                    softWrap = false,
                                )
                            }
                            if (visiblePaths.hiddenCount > 0) {
                                Text(
                                    text = "+${visiblePaths.hiddenCount}",
                                    style = AragentMono.label.tnum,
                                    color = syntax.meta,
                                    softWrap = false,
                                )
                            }
                        }
                        if ("No files found matching pattern" in lines) {
                            Text(
                                text = "No files found matching pattern",
                                style = AragentMono.label,
                                color = syntax.output,
                                softWrap = wrap,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                        OutputWarnFooter(presentation.warnings)
                    }
                }
                presentation.memoryDisplay != null -> {
                    // Structured memory rows (see MemoryDisplayView);
                    // unparseable payloads keep the raw fallback below.
                    MemoryDisplayView(
                        display = presentation.memoryDisplay,
                        wrap = wrap,
                    )
                    OutputWarnFooter(presentation.warnings)
                }
                presentation.primaryText.isNotEmpty() -> {
                    Column(modifier = Modifier.fillMaxWidth()) {
                        taskReportBody(
                            text = presentation.primaryText,
                            markdown = taskReportUsesMarkdown(canonicalToolName, tool.running, failed),
                            wrap = wrap,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        OutputWarnFooter(presentation.warnings)
                    }
                }
            }
            if (presentation.images.isNotEmpty() || tool.truncated) {
                Column(modifier = Modifier.fillMaxWidth()) {
                    ToolResultImages(presentation.images)
                    if (tool.truncated) {
                        Text(
                            text = stringResource(R.string.tool_output_truncated),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            softWrap = wrap,
                            // Pair tools: tap opens the pair sheet
                            // output-first (header expand is
                            // input-first for the same tools).
                            modifier = Modifier
                                .padding(vertical = spacing.xs)
                                .then(
                                    if (canonicalToolName == "bash" ||
                                        canonicalToolName == "shell" ||
                                        canonicalToolName == "eval"
                                    ) {
                                        Modifier.clickable { showOutputFull = true }
                                    } else {
                                        Modifier
                                    },
                                ),
                        )
                    }
                }
            }
        }
    }
    val outputTabs = when {
        useMultiEdit -> presentation.editFiles.size
        isWriteMulti -> presentation.writeFiles.size
        presentation.grepGroups.size > 1 -> presentation.grepGroups.size
        isRead -> readTargetLines.size
        else -> 1
    }
    val drillChildId = remember(canonicalToolName, tool.detailsJson) {
        if (canonicalToolName == "task") tool.childSessionId() else null
    }
    // `task` never opens the generic full view (Step 2.6): its only
    // presentation is the native task card + child-session drill-in.
    // With a child id the header expand opens that session directly;
    // without one (running before the child id exists) no expand
    // action shows at all, and every FullViewSheet branch below is
    // suppressed for task regardless of the saved show*Full flags.
    val allowGenericFullView = canOpenGenericFullView(canonicalToolName)
    val hasHeaderExpandAction = !isTodo && allowGenericFullView &&
        (hasOutput || isRead || isWriteCard || useMultiEdit ||
            !presentation.diffLines.isNullOrEmpty() ||
            presentation.grepGroups.isNotEmpty() ||
            outputFullText.isNotBlank())
    val onHeaderExpand: () -> Unit = {
        when {
            useMultiEdit -> multiDiffPath = presentation.editFiles.firstOrNull()?.path
            isEditFamily -> diffDialogPath = singleEditPath
            isWriteMulti -> writeFullPath = presentation.writeFiles.firstOrNull()?.path
            isSingleWrite && writeContent != null -> showWriteFull = true
            isRead -> {
                readFullTab = 0
                showReadFull = true
            }
            presentation.grepGroups.size > 1 -> showGrepFull = true
            // bash/shell/eval open the no-tabs input+output sheet
            // (output stays reachable via the truncated-output expand).
            canonicalToolName == "bash" || canonicalToolName == "shell" ||
                canonicalToolName == "eval" -> showInputFull = true
            else -> showOutputFull = true
        }
    }
    // Wrap only for long-line text outputs (never 1-line errors,
    // empty, Glob, or multi-file Read).
    val showOutputWrapButton = remember(
        hasOutput,
        failed,
        denied,
        errorText,
        tool.output,
        canonicalToolName,
        presentation.outputText,
        presentation.readTargets.size,
    ) {
        toolOutputWrapButtonVisible(
            hasOutput = hasOutput,
            hasLongLine = outputHasLongLine(
                if (failed || denied) errorText else presentation.outputText,
            ),
            isSingleLineError = (failed || denied) &&
                errorExcerptLines(errorText.ifBlank { tool.output }, maxLines = 2).size <= 1,
            excludedToolOutput = canonicalToolName in setOf("glob", "find", "task"),
        )
    }
    // `:outline` reads: compact input bottom padding.
    val isOutlineRead = remember(isRead, readTargetLines, presentation.primaryText) {
        isRead && (
            readTargetLines.any(::isOutlineReadTarget) ||
                presentation.primaryText.lineSequence()
                    .firstOrNull { it.isNotBlank() }
                    ?.let(::readLineCarriesOwnRange) == true
            )
    }
    // Over-cap Glob reports overflow for the expanded-card arrow.
    val globOutputCapped = remember(canonicalToolName, presentation.primaryText) {
        canonicalToolName == "glob" && globVisiblePaths(
            splitVerbatimLines(presentation.primaryText)
                .map { it.trim() }
                .filter { it.isNotEmpty() && it != "No files found matching pattern" },
        ).hiddenCount > 0
    }
    val fullViewInputBlock: FullViewBlock? = remember(
        canonicalToolName,
        expandedInputLabel,
        expandedText,
        inputMarkdown,
        isAsk,
        isTodo,
    ) {
        val input = expandedInputLabel?.takeIf { it.isNotBlank() }
            ?: expandedText.takeIf { it.isNotBlank() }
        if (isAsk || isTodo || input == null) {
            null
        } else {
            FullViewBlock(
                content = fullViewNormalizedContent(input),
                language = when {
                    inputMarkdown -> FULLVIEW_MARKDOWN_LANGUAGE
                    canonicalToolName == "bash" || canonicalToolName == "shell" -> "Bash"
                    canonicalToolName == "eval" -> "Python"
                    else -> ""
                },
                defaultWrap = true,
            )
        }
    }
    val inspectOnToggle = LocalToolInspectOnToggle.current
    val quoteToolText = LocalToolQuote.current
    val onCardToggle: () -> Unit = {
        runToolExpandToggle(
            current = expanded,
            onBeforeStateChange = {
                inspectOnToggle?.invoke()
                expansionReporter?.invoke(tool.id, !expanded)
            },
            onStateChange = { expanded = it },
        )
    }
    Column(modifier = Modifier.fillMaxWidth()) {
        ToolContainer(
            toolKey = tool.id,
            expanded = expanded,
            onToggle = onCardToggle,
            title = headerTitle,
            titleItalic = spec.titleItalic,
            metaPills = metaPills,
            headerInputText = collapsedHeaderInput,
            headerInputPolicy = headerInputPolicy,
            onLongClick = {
                haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                menuExpanded = true
            },
            running = tool.running,
            warningBadge = presentation.warnings.badgeCount,
            drillContentDescription = if (drillChildId != null && openChildSession != null) {
                stringResource(R.string.drill_open_child)
            } else {
                null
            },
            onDrillClick = if (drillChildId != null && openChildSession != null) {
                { openChildSession(drillChildId, tool.taskRoleLabel()) }
            } else {
                null
            },
            taskProgress = taskProgress,
            taskRunning = canonicalToolName == "task" && tool.running,
            outputOverflows = outputOverflowMeasured || globOutputCapped,
            compactInputBottom = isOutlineRead,
            truncated = tool.truncated,
            outputTabCount = outputTabs,
            hasHeaderExpandAction = hasHeaderExpandAction,
            onHeaderExpand = onHeaderExpand,
            inputContent = inputContent,
            showOutput = !hasMultiFiles || expandedMultiFiles.isNotEmpty(),
            outputContent = { wrap -> expandedOutputContent(wrap) },
            showOutputWrapButton = showOutputWrapButton,
            onOutputOverflowChange = { outputOverflowMeasured = it },
        )
        if (collapsedErrorLines.isNotEmpty()) {
            InlineErrorExcerpt(lines = collapsedErrorLines)
        }
        DropdownMenu(
            expanded = menuExpanded,
            onDismissRequest = { menuExpanded = false },
        ) {
            AragentMenuItem(
                text = stringResource(R.string.tool_copy_input),
                textStyle = MaterialTheme.typography.labelLarge,
                onClick = { copyText(menuInputText) { menuExpanded = false } },
                enabled = menuInputText.isNotEmpty(),
                modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
            )
            AragentMenuItem(
                text = stringResource(R.string.tool_copy_output),
                textStyle = MaterialTheme.typography.labelLarge,
                onClick = { copyText(menuOutputText) { menuExpanded = false } },
                enabled = menuOutputText.isNotEmpty(),
                modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
            )
            if (menuErrorText.isNotEmpty()) {
                AragentMenuItem(
                    text = stringResource(R.string.tool_copy_error),
                    textStyle = MaterialTheme.typography.labelLarge,
                    onClick = { copyText(menuErrorText) { menuExpanded = false } },
                    enabled = true,
                    modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                )
            }
            if (quoteToolText != null) {
                val quotePayload = menuOutputText.ifBlank { menuInputText }
                AragentMenuItem(
                    text = stringResource(R.string.message_quote),
                    textStyle = MaterialTheme.typography.labelLarge,
                    onClick = {
                        quoteToolText(quotePayload)
                        menuExpanded = false
                    },
                    enabled = quotePayload.isNotBlank(),
                    modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                )
            }
        }
        if (allowGenericFullView && multiDiffPath != null) {
            val path = multiDiffPath.orEmpty()
            val files = presentation.editFiles
            val initial = files.indexOfFirst { it.path == path }.coerceAtLeast(0)
            val multiEditTabs = fullViewShowsTabs(
                canonicalToolName = canonicalToolName,
                fileCount = fullViewFileCount(
                    canonicalToolName = canonicalToolName,
                    editFileCount = files.size,
                    writeFileCount = presentation.writeFiles.size,
                    grepGroupCount = presentation.grepGroups.size,
                    readTargetCount = readTargetLines.size,
                ),
            )
            FullViewSheet(
                toolTitle = displayName,
                tabs = fullViewTabsWithPathInput(fullViewEditTabs(files, LocalWorkspaceRoot.current)),
                initialTab = initial,
                config = FullViewConfig(
                    inputBlock = fullViewInputBlock,
                    showTabs = multiEditTabs,
                    metaPills = metaPills,
                    warningBadge = presentation.warnings.badgeCount,
                    taskCurrentTool = taskProgress,
                ),
            ) { multiDiffPath = null }
        }
        if (allowGenericFullView && showGrepFull && presentation.grepGroups.size > 1) {
            val lastGroupIndex = presentation.grepGroups.lastIndex
            val tabs = presentation.grepGroups.mapIndexed { groupIndex, group ->
                val body = group.matches.joinToString("\n") { match ->
                    "${match.lineNo}${match.marker} ${match.text}"
                }
                // ast_grep `meta:` trailer lines were dropped from the
                // inline preview; keep them attached to the last file's
                // tab so the multi-file full view does not lose them.
                val withTrailer = if (groupIndex == lastGroupIndex &&
                    presentation.grepTrailer.isNotEmpty()
                ) {
                    body + "\n" + presentation.grepTrailer.joinToString("\n")
                } else {
                    body
                }
                FullViewTab(
                    title = group.file.substringAfterLast('/'),
                    fullPath = group.file.withoutWorkspaceRoot(LocalWorkspaceRoot.current),
                    content = withTrailer,
                )
            }
            FullViewSheet(
                toolTitle = displayName,
                tabs = fullViewTabsWithPathInput(tabs),
                initialTab = 0,
                config = FullViewConfig(
                    inputBlock = fullViewInputBlock,
                    showTabs = fullViewShowsTabs(
                    canonicalToolName = canonicalToolName,
                    fileCount = fullViewFileCount(
                        canonicalToolName = canonicalToolName,
                        editFileCount = presentation.editFiles.size,
                        writeFileCount = presentation.writeFiles.size,
                        grepGroupCount = presentation.grepGroups.size,
                        readTargetCount = readTargetLines.size,
                        ),
                    ),
                    metaPills = metaPills,
                    warningBadge = presentation.warnings.badgeCount,
                    taskCurrentTool = taskProgress,
                ),
            ) { showGrepFull = false }
        }
        // Step 2: no Command/Output pair tabs. bash/shell/eval show
        // the input block above the output body (single tab, no
        // strip); every other tool shows its single output body.
        // `task` is fully suppressed by [allowGenericFullView].
        val isPairFullTool = canonicalToolName == "bash" ||
            canonicalToolName == "shell" ||
            canonicalToolName == "eval"
        val showPairFull = allowGenericFullView && isPairFullTool &&
            ((showInputFull && expandedText.isNotBlank()) ||
                (showOutputFull && outputFullText.isNotBlank()))
        val showGenericOutputFull = allowGenericFullView && !isPairFullTool &&
            showOutputFull && outputFullText.isNotBlank()
        if (showPairFull) {
            val outputTab = FullViewTab(
                title = displayName,
                fullPath = displayName,
                content = outputFullText,
                defaultWrap = !fullViewDefaultsNoWrap(canonicalToolName),
            )
            FullViewSheet(
                toolTitle = displayName,
                tabs = listOf(outputTab),
                config = FullViewConfig(
                    inputBlock = fullViewInputBlock,
                    showTabs = false,
                    metaPills = metaPills,
                    warningBadge = presentation.warnings.badgeCount,
                    taskCurrentTool = taskProgress,
                ),
            ) {
                showInputFull = false
                showOutputFull = false
            }
        } else if (showGenericOutputFull) {
            FullViewSheet(
                toolTitle = displayName,
                tabs = listOf(
                    FullViewTab(
                        title = displayName,
                        fullPath = displayName,
                        content = outputFullText,
                        defaultWrap = !fullViewDefaultsNoWrap(canonicalToolName),
                    ),
                ),
                config = FullViewConfig(
                    inputBlock = fullViewInputBlock,
                    metaPills = metaPills,
                    warningBadge = presentation.warnings.badgeCount,
                    taskCurrentTool = taskProgress,
                ),
            ) {
                showOutputFull = false
            }
        }
        if (allowGenericFullView && showWriteFull && writeContent != null) {
            val content = writeContent
            val path = singleWritePath.withoutWorkspaceRoot(LocalWorkspaceRoot.current)
            FullViewSheet(
                toolTitle = displayName,
                tabs = listOf(
                    FullViewTab(
                        title = path.ifBlank { displayName }.substringAfterLast('/'),
                        fullPath = path.ifBlank { displayName },
                        content = content,
                    ),
                ),
                config = FullViewConfig(
                    inputBlock = fullViewInputBlock,
                    metaPills = metaPills,
                    warningBadge = presentation.warnings.badgeCount,
                    taskCurrentTool = taskProgress,
                ),
            ) { showWriteFull = false }
        }
        if (allowGenericFullView) writeFullPath?.let { path ->
            val files = presentation.writeFiles
            val initial = files.indexOfFirst { it.path == path }.coerceAtLeast(0)
            FullViewSheet(
                toolTitle = displayName,
                tabs = fullViewTabsWithPathInput(fullViewWriteTabs(files, LocalWorkspaceRoot.current)),
                initialTab = initial,
                config = FullViewConfig(
                    inputBlock = fullViewInputBlock,
                    showTabs = fullViewShowsTabs(
                    canonicalToolName = canonicalToolName,
                    fileCount = fullViewFileCount(
                        canonicalToolName = canonicalToolName,
                        editFileCount = presentation.editFiles.size,
                        writeFileCount = files.size,
                        grepGroupCount = presentation.grepGroups.size,
                        readTargetCount = readTargetLines.size,
                        ),
                    ),
                    metaPills = metaPills,
                    warningBadge = presentation.warnings.badgeCount,
                    taskCurrentTool = taskProgress,
                ),
            ) { writeFullPath = null }
        }
        if (allowGenericFullView && showReadFull) {
            val sectionCount = readSections.count { it.first != null }
            val notePathCount = NOTE_INTERPRETED_COUNT_REGEX
                .find(presentation.primaryText.trimStart())?.groupValues?.get(1)?.toIntOrNull() ?: 0
            val readFileCount = maxOf(readTargetLines.size, sectionCount, notePathCount)
            val multiRead = readFileCount > 1 ||
                presentation.primaryText.startsWith("Note: interpreted as")
            val singleTarget = readTargetLines.firstOrNull().orEmpty()
            val fallbackTitle = if (multiRead) {
                pluralStringResource(R.plurals.tool_read_files_count, readFileCount, readFileCount)
            } else {
                singleTarget
            }
            val singlePath = singleTarget.withoutWorkspaceRoot(LocalWorkspaceRoot.current)
                .ifBlank { fallbackTitle }
            // FullView 1.3 tabs come from the same readSections that
            // readFullViewTabIndex indexes, so tapping a multi-file row
            // opens its file tab directly. Note-only multi-file reads
            // split the primary text itself.
            val sectionTabs = when {
                readSections.isNotEmpty() -> fullViewReadTabs(readSections, LocalWorkspaceRoot.current)
                multiRead -> fullViewReadTabs(presentation.primaryText, LocalWorkspaceRoot.current)
                else -> emptyList()
            }
            val tabs = sectionTabs.ifEmpty {
                listOf(
                    FullViewTab(
                        title = singlePath.ifBlank { displayName },
                        fullPath = singlePath,
                        content = presentation.primaryText,
                        startLine = fullViewStartLineOf(singleTarget),
                    ),
                )
            }
            val finalTabs = if (tabs.size > 1) fullViewTabsWithPathInput(tabs) else tabs
            val initialReadTab = if (finalTabs.size > 1) {
                readFullTab.coerceIn(0, finalTabs.lastIndex)
            } else {
                0
            }
            FullViewSheet(
                toolTitle = displayName,
                tabs = finalTabs,
                initialTab = initialReadTab,
                config = FullViewConfig(
                    inputBlock = fullViewInputBlock,
                    showTabs = fullViewShowsTabs(
                    canonicalToolName = canonicalToolName,
                    fileCount = fullViewFileCount(
                        canonicalToolName = canonicalToolName,
                        editFileCount = presentation.editFiles.size,
                        writeFileCount = presentation.writeFiles.size,
                        grepGroupCount = presentation.grepGroups.size,
                        readTargetCount = tabs.size,
                        ),
                    ),
                    metaPills = metaPills,
                    warningBadge = presentation.warnings.badgeCount,
                    taskCurrentTool = taskProgress,
                ),
            ) { showReadFull = false }
        }
        val dialogLines = diffDialogPath?.let { path ->
            presentation.editFiles.firstOrNull { it.path == path }?.diffLines ?: presentation.diffLines
        }
        if (allowGenericFullView && diffDialogPath != null && !dialogLines.isNullOrEmpty()) {
            val path = diffDialogPath.orEmpty()
                .withoutWorkspaceRoot(LocalWorkspaceRoot.current)
            FullViewSheet(
                toolTitle = displayName,
                tabs = listOf(
                    FullViewTab(
                        title = path.ifBlank { displayName }.substringAfterLast('/'),
                        fullPath = path,
                        content = dialogLines.orEmpty()
                            .joinToString("\n") { fullViewDiffLineText(it) },
                        language = "diff",
                        isDiff = true,
                    ),
                ),
                config = FullViewConfig(
                    inputBlock = fullViewInputBlock,
                    metaPills = metaPills,
                    warningBadge = presentation.warnings.badgeCount,
                    taskCurrentTool = taskProgress,
                ),
            ) { diffDialogPath = null }
        }
    }
}


private data class ReadFileSection(val target: String, val lines: List<String>)

private data class MultiFileRow(
    val path: String,
    val range: String? = null,
    val countLabel: String? = null,
)

/** One collapsed file row of a multi-file tool input: full relative path,
 *  optional range/count metadata, and a chevron that toggles its output. */
@Composable
private fun multiFileInputRow(
    row: MultiFileRow,
    expanded: Boolean,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    val syntax = LocalToolSyntaxColors.current
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = TOOL_HEADER_COMPACT_SIZE)
            .clip(MaterialTheme.shapes.small)
            .clickable(onClick = onToggle)
            .padding(start = spacing.xs, end = spacing.xxs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        Icon(
            imageVector = fileTypeIcon(row.path),
            contentDescription = null,
            tint = Color.Unspecified,
            modifier = Modifier.size(dimens.iconSm),
        )
        StartTruncatingPathText(
            path = row.path,
            modifier = Modifier.weight(1f),
        )
        if (!row.range.isNullOrBlank()) {
            Text(
                text = row.range,
                style = AragentMono.label.tnum,
                color = syntax.meta,
                softWrap = false,
                maxLines = 1,
            )
        }
        if (!row.countLabel.isNullOrBlank()) {
            AragentPill(text = row.countLabel)
        }
        Box(
            modifier = Modifier.size(TOOL_HEADER_COMPACT_SIZE),
            contentAlignment = Alignment.Center,
        ) {
            ChevronGlyph(expanded = expanded)
        }
    }
}

@Composable
private fun multiReadFileHeader(displayPath: String, range: String?) {
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    val syntax = LocalToolSyntaxColors.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = spacing.xs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        Icon(
            imageVector = fileTypeIcon(displayPath),
            contentDescription = null,
            tint = Color.Unspecified,
            modifier = Modifier.size(dimens.iconSm),
        )
        StartTruncatingPathText(
            path = displayPath,
            modifier = Modifier.weight(1f),
        )
        if (!range.isNullOrBlank()) {
            Text(
                text = range,
                style = AragentMono.label.tnum,
                color = syntax.meta,
                softWrap = false,
                maxLines = 1,
            )
        }
    }
}

@Composable
@Suppress("LongParameterList")
private fun multiReadFileLines(
    target: String,
    rawPath: String,
    lines: List<String>,
    wrap: Boolean,
    onOpenFull: () -> Unit,
) {
    val syntax = LocalToolSyntaxColors.current
    val startLine = toolReadStartLine(toolReadTargetRange(target))
    val gutterWidth = rememberLineNumberGutterWidth(startLine + lines.size - 1)
    val hideGutter = readShouldHideGutter(target, lines)
    val highlighted = rememberHighlightedLines(
        code = lines.joinToString("\n"),
        language = rawPath,
    )
    val visibleLines = remember(lines) { lines.take(EXPANDED_LINE_CAP) }
    visibleLines.forEachIndexed { lineIndex, line ->
        ToolGutterLine(
            number = (startLine + lineIndex).toString(),
            text = line,
            gutterWidth = gutterWidth,
            wrap = wrap,
            color = syntax.output,
            highlighted = highlighted.getOrNull(lineIndex),
            showGutter = !hideGutter,
        )
    }
    if (lines.size > EXPANDED_LINE_CAP) {
        TruncatedFooter(
            label = stringResource(
                R.string.tool_truncated_more_lines,
                lines.size - EXPANDED_LINE_CAP,
                EXPANDED_LINE_CAP,
                lines.size,
            ),
            onOpen = onOpenFull,
        )
    }
}

/** Output body of one expanded multi-read file: path label, numbered
 *  lines, and a truncated-footer link into the full-view tab. */
@Composable
@Suppress("LongParameterList")
private fun multiReadFileOutput(
    item: ReadFileSection,
    wrap: Boolean,
    showSeparator: Boolean,
    onOpenFull: () -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    val rawPath = toolReadTargetPath(item.target)
    val displayPath = rawPath.withoutWorkspaceRoot(LocalWorkspaceRoot.current)
    val range = toolReadTargetRange(item.target)
    val lines = item.lines
    if (showSeparator) {
        Spacer(modifier = Modifier.height(spacing.sm))
        HorizontalDivider(
            color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50),
            thickness = 1.dp,
            modifier = Modifier.fillMaxWidth(),
        )
        Spacer(modifier = Modifier.height(spacing.sm))
    }
    multiReadFileHeader(displayPath = displayPath, range = range)
    multiReadFileLines(
        target = item.target,
        rawPath = rawPath,
        lines = lines,
        wrap = wrap,
        onOpenFull = onOpenFull,
    )
}

/** Fade-in duration for expanded fold content (§4). */
private const val FOLD_FADE_DURATION_MS = 100

/** EaseOutCubic control-point anchors for the fold fade (§4). */
private const val FOLD_FADE_EASING_X1 = 0.33f
private const val FOLD_FADE_EASING_X2 = 0.68f

private val FoldFadeEasing = CubicBezierEasing(FOLD_FADE_EASING_X1, 1f, FOLD_FADE_EASING_X2, 1f)

/** Shared expand/collapse fold for card bodies: height changes instantly
 *  on toggle (no height tween, no scroll compensation, §1/§4); expanded
 *  content fades in 100ms EaseOutCubic via a draw-phase graphicsLayer
 *  alpha, skipped under Reduce Motion. The node is emitted only while
 *  visible so the collapsed card ends right below its header. */
@Composable
internal fun FoldVisibility(
    visible: Boolean,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    if (!visible) return
    val reduceMotion = rememberReduceMotion()
    val alpha = remember { Animatable(if (reduceMotion) 1f else 0f) }
    LaunchedEffect(Unit) {
        if (reduceMotion) {
            alpha.snapTo(1f)
        } else {
            alpha.animateTo(
                targetValue = 1f,
                animationSpec = tween(
                    durationMillis = FOLD_FADE_DURATION_MS,
                    easing = FoldFadeEasing,
                ),
            )
        }
    }
    Box(modifier = modifier.graphicsLayer { this.alpha = alpha.value }) {
        content()
    }
}

/** Visible todo body meta counters: zero-count items are hidden (§6). */
internal enum class TodoMetaKind { Active, Blocked, Upcoming, Done }

internal fun todoVisibleMetaKinds(counts: TodoCounts?): List<TodoMetaKind> {
    if (counts == null) return emptyList()
    return buildList {
        if (counts.active > 0) add(TodoMetaKind.Active)
        if (counts.blocked > 0) add(TodoMetaKind.Blocked)
        if (counts.upcoming > 0) add(TodoMetaKind.Upcoming)
        if (counts.done > 0) add(TodoMetaKind.Done)
    }
}

private fun isTodoPhaseHeaderLine(line: String, beforeDoneTitles: Set<String>): Boolean =
    line.isNotBlank() &&
        !isTodoErrorLine(line) &&
        todoLineDepth(line, beforeDoneTitles) == 0 &&
        todoLineState(line, beforeDoneTitles) == TodoLineState.Normal

/** Todo body lines with phases that have no visible task rows dropped
 *  (§6: empty phases hide). Pure; unit-tested. */
internal fun visibleTodoBodyLines(
    lines: List<String>,
    beforeDoneTitles: Set<String>,
): List<String> {
    val out = ArrayList<String>(lines.size)
    var index = 0
    while (index < lines.size) {
        if (!isTodoPhaseHeaderLine(lines[index], beforeDoneTitles)) {
            out += lines[index]
            index++
            continue
        }
        var end = index + 1
        while (end < lines.size && !isTodoPhaseHeaderLine(lines[end], beforeDoneTitles)) end++
        val hasTask = (index + 1 until end).any { i ->
            lines[i].isNotBlank() && todoLineState(lines[i], beforeDoneTitles) != TodoLineState.Normal
        }
        if (hasTask) {
            for (i in index until end) out += lines[i]
        }
        index = end
    }
    return out
}

/** Todo expanded body: counter line (active/upcoming/done as compact
 *  text marks `○ N` / `! N` / `✓ N`, Cards+Cleanup package 4 — no
 *  vector Bolt/Clock/Check icons) over the task lines. Tree glyphs
 *  are gone; structure comes from a 16dp (`lg` token) indent per
 *  depth level plus the kept roman phase numbers and status glyphs.
 *  Line colors/decoration keep the prior todo state semantics.
 *  Zero-count counters and phases with no visible tasks are hidden. */
@Composable
@OptIn(ExperimentalLayoutApi::class)
private fun TodoBodyView(
    presentation: ToolPresentation,
    color: Color,
    dialogTitle: String,
) {
    val spacing = LocalAragentSpacingTokens.current
    val dimmedColor = MaterialTheme.colorScheme.onSurfaceVariant
    val successColor = LocalStatusColors.current.success
    val workspaceRoot = LocalWorkspaceRoot.current
    val allLines = remember(presentation.primaryText, presentation.todoBeforeDoneTitles) {
        visibleTodoBodyLines(
            lines = splitVerbatimLines(withoutTodoRemainingItemsSection(presentation.primaryText)),
            beforeDoneTitles = presentation.todoBeforeDoneTitles,
        )
    }
    val visibleLines = visibleVerbatimLines(allLines, keepTail = true, cap = TOOL_INLINE_LINE_CAP)
    var showFull by remember(presentation.primaryText) { mutableStateOf(false) }
    Column(modifier = Modifier.fillMaxWidth()) {
        // Top counter: compact text marks + numbers, no status words
        // and no vector icons; zero-count items are omitted entirely.
        // Active and upcoming share the `○` mark (upcoming dimmer),
        // matching the per-task TodoStatusIcon tones.
        presentation.todoCounts?.let { counts ->
            val kinds = todoVisibleMetaKinds(counts)
            val counterText = { value: Int -> value.toString() }
            if (kinds.isNotEmpty()) {
                FlowRow(
                    modifier = Modifier.fillMaxWidth().padding(bottom = spacing.xs),
                    horizontalArrangement = Arrangement.spacedBy(spacing.sm),
                    verticalArrangement = Arrangement.spacedBy(spacing.xxs),
                ) {
                    kinds.forEach { kind ->
                        val (mark, markColor, count) = when (kind) {
                            TodoMetaKind.Active -> Triple("○", MaterialTheme.colorScheme.onSurface, counts.active)
                            TodoMetaKind.Blocked -> Triple("!", MaterialTheme.colorScheme.error, counts.blocked)
                            TodoMetaKind.Upcoming -> Triple(
                                "○",
                                MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha75),
                                counts.upcoming,
                            )
                            TodoMetaKind.Done -> Triple("✓", successColor, counts.done)
                        }
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
                        ) {
                            Text(
                                text = mark,
                                style = MaterialTheme.typography.labelMedium.copy(
                                    fontWeight = normalizedFontWeight(FontWeight.Bold, systemFontWeightAdjustment()),
                                ),
                                color = markColor,
                                softWrap = false,
                                maxLines = 1,
                            )
                            Text(
                                text = counterText(count),
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                softWrap = false,
                                maxLines = 1,
                                overflow = TextOverflow.Clip,
                            )
                        }
                    }
                }
            }
        }
        // Icons only per row: status is carried by [TodoStatusIcon]
        // (completed struck green, in-progress foreground semibold,
        // blocked error with its note suffix, pending dim) — no
        // textual status words in the body.
        visibleLines.forEach { line ->
            val state = todoLineState(line, presentation.todoBeforeDoneTitles)
            val statusString = todoIconStatus(line, state)
            val lineColor = when {
                isTodoErrorLine(line) -> color
                statusString == "blocked" -> MaterialTheme.colorScheme.error
                state == TodoLineState.DoneBefore || state == TodoLineState.DoneJustNow -> successColor
                statusString == "in_progress" -> color
                state == TodoLineState.Pending -> dimmedColor
                else -> color
            }
            val struck = !isTodoErrorLine(line) && (
                state == TodoLineState.DoneBefore || state == TodoLineState.DoneJustNow
                )
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = spacing.lg * todoLineDepth(line, presentation.todoBeforeDoneTitles)),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(spacing.sm),
            ) {
                if (statusString != null) {
                    TodoStatusIcon(status = statusString)
                }
                Text(
                    text = todoDisplayText(line, workspaceRoot),
                    style = AragentMono.label.copy(
                        fontWeight = if (statusString == "in_progress") {
                            FontWeight.SemiBold
                        } else {
                            FontWeight.Normal
                        },
                        textDecoration = if (struck) TextDecoration.LineThrough else TextDecoration.None,
                    ),
                    color = lineColor,
                    softWrap = true,
                    modifier = Modifier.weight(1f),
                )
            }
        }
    }
    if (allLines.size > TOOL_INLINE_LINE_CAP) {
        TruncatedFooter(
            label = stringResource(R.string.tool_truncated_earlier_lines, allLines.size - TOOL_INLINE_LINE_CAP, TOOL_INLINE_LINE_CAP, allLines.size),
            onOpen = { showFull = true },
        )
    }
    if (showFull) {
        FullViewSheet(
            toolTitle = dialogTitle,
            tabs = listOf(
                FullViewTab(
                    title = dialogTitle,
                    fullPath = dialogTitle,
                    content = allLines.joinToString("\n"),
                ),
            ),
        ) { showFull = false }
    }
}



/** Grep/AstGrep gutter width: widest `lineNo+marker` text at the
 *  measured digit width (min 2 digits); the gap before the code
 *  column is a separate 6dp spacer in the row. Pure/testable. */
internal fun grepGutterWidthDp(digitWidthDp: Dp, maxGutterChars: Int): Dp =
    digitWidthDp * maxOf(2, maxGutterChars)

/** Structured memory body: headline plus one readable row per memory
 *  record — scope/state chips (meta pills), body text, and muted
 *  context. Raw record ids and raw `items` JSON never render here
 *  (see [memoryDisplayOf]); unparseable payloads never reach this
 *  view (the generic raw-text branch handles them). */
@Composable
@Suppress("FunctionNaming")
private fun MemoryDisplayView(
    display: MemoryDisplay,
    wrap: Boolean,
) {
    val spacing = LocalAragentSpacingTokens.current
    val syntax = LocalToolSyntaxColors.current
    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(spacing.xs),
    ) {
        if (display.headline.isNotBlank()) {
            Text(
                text = display.headline,
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                softWrap = wrap,
                modifier = Modifier.fillMaxWidth(),
            )
        }
        display.items.forEach { item ->
            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(spacing.xxs),
            ) {
                val chips = buildList {
                    item.scope?.takeIf { it.isNotBlank() }?.let {
                        add(MetaPillSegment(text = it, icon = MetaPillIcon.Memory))
                    }
                    item.state?.takeIf { it.isNotBlank() }?.let {
                        add(MetaPillSegment(text = it))
                    }
                }
                if (chips.isNotEmpty()) {
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(spacing.xs),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        chips.forEach { chip -> ToolMetaPill(spec = chip) }
                    }
                }
                Text(
                    text = item.body,
                    style = AragentMono.label,
                    color = syntax.output,
                    softWrap = wrap,
                    modifier = Modifier.fillMaxWidth(),
                )
                item.context?.takeIf { it.isNotBlank() }?.let { context ->
                    Text(
                        text = context,
                        style = AragentMono.label,
                        color = syntax.meta,
                        softWrap = wrap,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        }
    }
}

/** Grep expanded body: per-file header with match count, matches under
 *  it with the literal query substring highlighted, head-capped at
 *  [TOOL_INLINE_MATCH_CAP] matches (per-file headers preserved; groups
 *  past the cap are hidden whole). A single group whose file is the
 *  searched path drops its header — the card header already shows it
 *  ([shouldHideGrepGroupHeader]). Trailer lines render after. Two
 *  columns per match (gutter + weighted code) so wrapped
 *  continuations align under the code, not the gutter. */
@Composable
@Suppress("FunctionNaming", "LongMethod", "CyclomaticComplexMethod", "LongParameterList")
private fun GrepGroupsView(
    groups: List<GrepFileGroup>,
    trailer: List<String>,
    query: String?,
    color: Color,
    searchPath: String? = null,
    wrap: Boolean = true,
) {
    val syntax = LocalToolSyntaxColors.current
    val semiBold = normalizedFontWeight(FontWeight.SemiBold, systemFontWeightAdjustment())
    val highlightStyle = SpanStyle(
        background = LocalStatusColors.current.warning.copy(alpha = 0.22f),
        color = MaterialTheme.colorScheme.onSurface,
        fontWeight = semiBold,
    )
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer()
    val gutterWidth = remember(groups, measurer, density) {
        val maxChars = groups.flatMap { it.matches }.maxOfOrNull { "${it.lineNo}${it.marker}".length } ?: 0
        val digitWidthDp = with(density) {
            measurer.measure(
                text = AnnotatedString("0"),
                style = AragentMono.label,
                overflow = TextOverflow.Clip,
                softWrap = false,
                maxLines = 1,
                constraints = Constraints(),
            ).size.width.toDp()
        }
        grepGutterWidthDp(digitWidthDp, maxChars)
    }
    var renderedMatches = 0
    val widthModifier = Modifier.fillMaxWidth()
    val columnModifier = if (wrap) Modifier.fillMaxWidth() else Modifier.width(IntrinsicSize.Max)
    Column(modifier = columnModifier) {
        groups.forEachIndexed { groupIndex, group ->
            if (renderedMatches >= TOOL_INLINE_MATCH_CAP) return@forEachIndexed
            val hideHeader = shouldHideGrepGroupHeader(groups.size, group.file, searchPath)
            var groupOpen by remember(group.file, groupIndex == 0) { mutableStateOf(groupIndex == 0 || hideHeader) }
            if (!hideHeader) {
                Row(
                    modifier = Modifier
                        .then(widthModifier)
                        .clip(MaterialTheme.shapes.small)
                        .background(MaterialTheme.colorScheme.surfaceContainerLow)
                        .clickable { groupOpen = !groupOpen }
                        .padding(vertical = LocalAragentSpacingTokens.current.sm),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.MatchRing,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSurface,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                    )
                    Text(
                        text = "${group.file} (${group.matches.size})",
                        style = MaterialTheme.typography.labelLarge.copy(fontWeight = semiBold),
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = if (wrap) TextOverflow.Ellipsis else TextOverflow.Clip,
                        softWrap = false,
                        modifier = if (wrap) Modifier.weight(1f) else Modifier,
                    )
                    ChevronGlyph(expanded = groupOpen)
                }
            }
            if (!groupOpen) return@forEachIndexed
            group.matches.forEach { match ->
                if (renderedMatches >= TOOL_INLINE_MATCH_CAP) return@forEach
                renderedMatches++
                val gutterText = "${match.lineNo}${match.marker}"
                val annotated = remember(match, query) {
                    buildAnnotatedString {
                        append(match.text)
                        highlightRanges(match.text, query).forEach { range ->
                            addStyle(highlightStyle, range.first, range.last + 1)
                        }
                    }
                }
                Row(modifier = widthModifier) {
                    Text(
                        text = gutterText,
                        style = AragentMono.label,
                        color = syntax.gutter,
                        softWrap = false,
                        textAlign = TextAlign.Start,
                        modifier = Modifier.width(gutterWidth),
                    )
                    Spacer(modifier = Modifier.width(LocalAragentSpacingTokens.current.dense))
                    Text(
                        text = annotated,
                        style = AragentMono.label,
                        color = color,
                        softWrap = wrap,
                        modifier = if (wrap) Modifier.weight(1f) else Modifier,
                    )
                }
            }
        }
        // Inline preview drops ast_grep `meta:` trailer lines (they stay
        // in the full-text dialog only); the full trailer is preserved
        // in the multi-file FullViewSheet body.
        previewGrepTrailer(trailer).forEach { line ->
            Text(
                text = line,
                style = AragentMono.label,
                color = syntax.gutter,
                softWrap = wrap,
                modifier = widthModifier,
            )
        }
    }
}

/** Todo status glyph (icons only, no status words): hollow square
 *  = pending, hollow square with a filled center dot = in-progress
 *  (foreground), GREEN square+check = completed. Blocked keeps
 *  the `!` in a square frame tinted error; abandoned dims the
 *  outline. Single source for the todo floating bar and
 *  the todo tool-card body. */
@Composable
fun TodoStatusIcon(status: String, modifier: Modifier = Modifier) {
    // Package 4 (owner): compact text marks like the mockup —
    // ✓ done (green), ○ pending/active, ! blocked, — abandoned.
    val colors = MaterialTheme.colorScheme
    val (mark, tint) = when (status) {
        "completed" -> "✓" to LocalStatusColors.current.success
        "blocked" -> "!" to colors.error
        "abandoned" -> "—" to colors.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60)
        else -> "○" to if (status == "in_progress") {
            colors.onSurface
        } else {
            colors.onSurfaceVariant.copy(alpha = AragentAlpha.alpha75)
        }
    }
    val bold = normalizedFontWeight(FontWeight.Bold, systemFontWeightAdjustment())
    Text(
        text = mark,
        color = tint,
        style = MaterialTheme.typography.labelMedium.copy(fontWeight = bold),
        softWrap = false,
        maxLines = 1,
        modifier = modifier,
    )
}

/** One `details.images` entry (host shape: base64 `data` + `mimeType`;
 *  `mime_type` accepted as fallback, per pi-agent `image_parts_from_details`
 *  in crates/pi-agent/src/loop.rs:101-125). */
@Immutable
data class ToolImageBlock(
    val data: String,
    val mimeType: String?,
)

/** Caps so a hostile/huge payload can neither blow up the card nor the
 *  decode: first 8 entries only, encoded length bounded per entry. */
private const val MAX_TOOL_IMAGE_BLOCKS = 8
private const val MAX_TOOL_IMAGE_ENCODED_CHARS = 4 * 1024 * 1024

/** Largest decoded side kept for a tool-result thumbnail (display is
 *  further capped by layout); bounds the pixel allocation per image. */
private const val TOOL_IMAGE_MAX_DIMENSION = 512

/**
 * Image entries from `details.images`, mirroring OMP's
 * `imageBlocksFromDetails` (tool-execution.ts:87-95): non-object details,
 * a non-array `images`, and entries whose `data`/`mimeType` are present
 * but not strings are dropped. Blank `data`, non-image mime types,
 * and over-budget payloads are dropped too — absent data renders as
 * absent, never as a fabricated image.
 *
 * Producers today: the host `read` raster attachments and MCP/host
 * tools attach `{data, mimeType}` base64 entries (crates/pi-agent/src/
 * loop.rs, crates/aragent/src/rpc/host_tools.rs); there is no path-based
 * entry shape, so `path`-only entries are ignored rather than guessing
 * a filesystem location from tool output.
 */
fun toolImagesFromDetails(detailsJson: String): List<ToolImageBlock> {
    if (detailsJson.isBlank()) return emptyList()
    return toolImagesFromDetails(parseToolJsonObject(detailsJson))
}

/** Root-taking overload for [toolImagesFromDetails] (parse-once). */
internal fun toolImagesFromDetails(root: JsonValue.Obj?): List<ToolImageBlock> {
    if (root == null) return emptyList()
    val items = (root.entries["images"] as? JsonValue.Arr)?.items ?: return emptyList()
    val images = ArrayList<ToolImageBlock>()
    for (item in items) {
        if (images.size >= MAX_TOOL_IMAGE_BLOCKS) break
        val entry = item as? JsonValue.Obj ?: continue
        val data = (entry.entries["data"] as? JsonValue.Str)?.value?.trim().orEmpty()
        if (data.isEmpty() || data.length > MAX_TOOL_IMAGE_ENCODED_CHARS) continue
        val mimeType = (entry.entries["mimeType"] ?: entry.entries["mime_type"])
            ?.let { (it as? JsonValue.Str)?.value?.trim()?.takeIf { mime -> mime.isNotEmpty() } }
        if (mimeType != null && !mimeType.startsWith("image/", ignoreCase = true)) continue
        images += ToolImageBlock(data, mimeType)
    }
    return images
}

/**
 * Bounded decode for one image entry: strips a `data:<mime>;base64,`
 * prefix when present, ignores whitespace in the payload, reads bounds
 * first, then downsamples (`inSampleSize`) so no side exceeds
 * [TOOL_IMAGE_MAX_DIMENSION]. Any failure — bad base64, undecodable
 * bytes, empty payload — returns null and the entry renders as nothing,
 * so malformed image data can never crash the card. Animated images
 * (GIF/WebP) show their first frame.
 */
internal fun decodeToolImage(data: String): ImageBitmap? = runCatching {
    val encoded = if (data.startsWith("data:")) {
        data.substringAfter("base64,", missingDelimiterValue = "")
    } else {
        data
    }.filterNot { it.isWhitespace() }
    val bytes = Base64.decode(encoded, Base64.DEFAULT)
    if (bytes.isEmpty()) return@runCatching null
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return@runCatching null
    var sample = 1
    while (bounds.outWidth / sample > TOOL_IMAGE_MAX_DIMENSION ||
        bounds.outHeight / sample > TOOL_IMAGE_MAX_DIMENSION
    ) {
        sample *= 2
    }
    val options = BitmapFactory.Options().apply { inSampleSize = sample }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)?.asImageBitmap()
}.getOrNull()

/** `details.images` thumbnails for the expanded preview, under the
 *  primary text. Collapsed cards stay text-only. */
@Composable
fun ToolResultImages(images: List<ToolImageBlock>) {
    if (images.isEmpty()) return
    Column(
        modifier = Modifier.fillMaxWidth().padding(vertical = LocalAragentSpacingTokens.current.sm),
        verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
    ) {
        images.forEach { image -> ToolResultImage(image) }
    }
}

@Composable
private fun ToolResultImage(image: ToolImageBlock) {
    // Decoded off the UI thread, keyed by content hash (hash + length +
    // mime): identical payloads keep one decode, a changed payload
    // re-decodes instead of showing the stale bitmap. Undecodable
    // entries hide silently (null bitmap below).
    val bitmap by produceState<ImageBitmap?>(
        initialValue = null,
        image.data.hashCode(),
        image.data.length,
        image.mimeType,
    ) {
        value = withContext(Dispatchers.Default) { decodeToolImage(image.data) }
    }
    val decoded = bitmap ?: return
    Image(
        bitmap = decoded,
        contentDescription = stringResource(R.string.tool_result_image),
        contentScale = ContentScale.Fit,
        modifier = Modifier
            .widthIn(max = 320.dp)
            .heightIn(max = 240.dp)
            .clip(MaterialTheme.shapes.small),
    )
}


private val diffHunkHeaderRegex = Regex("""@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@""")

private val diffHunkHeaderLineRegex = Regex("""^@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@.*$""")

/** True hunk headers carry no embedded engine number; numbered content rows
 *  whose text merely starts with `@@` (e.g. editing patch files) are data. */
internal fun isDiffHunkHeader(line: DiffLine): Boolean =
    line.number == null && diffHunkHeaderLineRegex.matches(line.text)

/** Line number per diff row aligned with [lines]: tracks `@@ -old,n +new,n @@`
 *  headers — added/context rows take the new-side counter, removed rows the
 *  old-side counter. Rows with an embedded engine number keep it (counters
 *  still advance); header rows and rows before any header map to null. */
internal fun diffLineNumbers(lines: List<DiffLine>): List<String?> {
    val out = ArrayList<String?>(lines.size)
    var oldLine: Int? = null
    var newLine: Int? = null
    for (line in lines) {
        if (isDiffEllipsisRow(line)) {
            out += null
            continue
        }
        if (isDiffHunkHeader(line)) {
            val match = diffHunkHeaderRegex.find(line.text)
            oldLine = match?.groupValues?.get(1)?.toIntOrNull()
            newLine = match?.groupValues?.get(2)?.toIntOrNull()
            out += null
            continue
        }
        out += line.number ?: when (line.kind) {
            DiffKind.Removed -> oldLine?.toString()
            DiffKind.Added, DiffKind.Context -> newLine?.toString()
        }
        when (line.kind) {
            DiffKind.Removed -> oldLine?.let { oldLine = it + 1 }
            DiffKind.Added -> newLine?.let { newLine = it + 1 }
            DiffKind.Context -> {
                oldLine?.let { oldLine = it + 1 }
                newLine?.let { newLine = it + 1 }
            }
        }
    }
    return out
}

/** Compact diff gutter width: measured digit width × digits of the
 *  widest line number (no separator char, right-aligned numbers),
 *  never below a 2-digit width; the 6dp gap before the code column
 *  is a separate spacer in the row. Digit width is measured by the
 *  caller (needs a [androidx.compose.ui.text.TextMeasurer]) so this
 *  formula stays pure and unit-testable. */
internal fun diffGutterWidthDp(digitWidthDp: Dp, gutterDigits: Int): Dp =
    maxOf(digitWidthDp * 2, digitWidthDp * gutterDigits)

/** Write line-number gutter width: measured digit width × digits of
 *  the last line number, floored at two digits (same compact formula
 *  as [diffGutterWidthDp]; the gap before code is a row spacer). */
internal fun writeGutterWidthDp(digitWidthDp: Dp, lineCount: Int): Dp =
    diffGutterWidthDp(digitWidthDp, lineCount.coerceAtLeast(1).toString().length)

/** Write line-number gutter measured from the active mono font's `0`
 *  glyph; recomputes when the digit count changes. */
@Composable
private fun rememberLineNumberGutterWidth(lineCount: Int): Dp {
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    return remember(lineCount, measurer, density) {
        val digitWidthDp = with(density) {
            measurer.measure(
                text = AnnotatedString("0"),
                style = AragentMono.label,
                overflow = TextOverflow.Clip,
                softWrap = false,
                maxLines = 1,
                constraints = Constraints(),
            ).size.width.toDp()
        }
        writeGutterWidthDp(digitWidthDp, lineCount)
    }
}

/** Language hint (file path or alias) for syntax-coloring context lines in
 *  [DiffLinesView]; empty leaves context lines plain. */
internal val LocalDiffLanguage = compositionLocalOf { "" }

/** Diff lines joined with unified-diff signs and highlighted as one text
 *  (diff mode: `+`/`-` rows stay single diff spans, context rows get
 *  syntax spans), sliced back to one [AnnotatedString] per input line. */
@Composable
private fun rememberDiffHighlightedLines(
    lines: List<DiffLine>,
    language: String,
): List<AnnotatedString> {
    val code = remember(lines) {
        lines.joinToString("\n") { line ->
            val sign = when (line.kind) {
                DiffKind.Added -> "+"
                DiffKind.Removed -> "-"
                DiffKind.Context -> " "
            }
            sign + line.text
        }
    }
    return rememberHighlightedLines(code = code, language = language, diffLines = true)
}

@Composable
fun DiffLinesView(
    lines: List<DiffLine>,
    modifier: Modifier = Modifier,
    foldContext: Boolean = true,
    gapExpanded: Map<Int, Int> = emptyMap(),
    onGapExpanded: ((Int) -> Unit)? = null,
    softWrap: Boolean = true,
    lineNumbers: List<String?>? = null,
) {
    if (lines.isEmpty()) return
    val diffLanguage = LocalDiffLanguage.current
    val highlightedLines = rememberDiffHighlightedLines(lines, diffLanguage)
    val statusColors = LocalStatusColors.current
    val syntax = LocalToolSyntaxColors.current
    val stripeColors = LocalAragentStripeColors.current
    val spacing = LocalAragentSpacingTokens.current
    val numbered = lines.any { it.number != null } || lineNumbers?.any { it != null } == true
    // Callers (expanded preview) may hoist gap state; otherwise keep it
    // here keyed by the diff lines (approval preview).
    val internalGaps = remember(lines) { mutableStateMapOf<Int, Int>() }
    val effectiveGaps: Map<Int, Int> = if (onGapExpanded != null) gapExpanded else internalGaps
    val gapSnapshot = effectiveGaps.toMap()
    val rows = remember(lines, foldContext, gapSnapshot) {
        if (foldContext) diffDisplayRows(lines, gapSnapshot) else lines.mapIndexed { index, line -> DiffDisplayRow.Line(line, index) }
    }
    // Gap rows are static (package 4): no expand handler wired.
    val gutterDigits = remember(lines, lineNumbers) { diffGutterDigits(lines, lineNumbers) }
    val textMeasurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val gutterWidth = remember(gutterDigits, textMeasurer, density) {
        val digitWidthDp = with(density) {
            textMeasurer.measure(
                text = AnnotatedString("0"),
                style = AragentMono.label,
                overflow = TextOverflow.Clip,
                softWrap = false,
                maxLines = 1,
                constraints = Constraints(),
            ).size.width.toDp()
        }
        diffGutterWidthDp(digitWidthDp, gutterDigits)
    }
    val signWidth = 10.dp
    val gutterGap = 6.dp
    // Code column start (sign + gutter + gap); hunk headers and fold
    // gaps pad to it so everything aligns on one column.
    val codeColumnStart = signWidth + if (numbered) gutterWidth + gutterGap else 0.dp
    Column(modifier = if (softWrap) modifier.fillMaxWidth() else modifier) {
        rows.forEach { row ->
            when (row) {
                is DiffDisplayRow.Gap -> {
                    // Package 4 (owner): static ellipsis marker like the
                    // mockup — the fold gap is not tappable text.
                    Row(
                        modifier = Modifier
                            .then(if (softWrap) Modifier.fillMaxWidth() else Modifier)
                            .padding(vertical = spacing.dense),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box(modifier = Modifier.width(codeColumnStart))
                        Text(
                            text = "···",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            softWrap = false,
                            maxLines = 1,
                        )
                    }
                }
                is DiffDisplayRow.Line -> {
                    val line = row.line
                    val displayNumber = diffRowDisplayNumber(row, lineNumbers)
                    val isHeader = isDiffHunkHeader(line)
                    if (isHeader) {
                        Row(
                            modifier = Modifier
                                .then(if (softWrap) Modifier.fillMaxWidth() else Modifier),
                        ) {
                            Box(modifier = Modifier.width(codeColumnStart))
                            if (softWrap) {
                                Text(
                                    text = line.text,
                                    style = AragentMono.label,
                                    color = syntax.meta,
                                    softWrap = true,
                                    modifier = Modifier.weight(1f),
                                )
                            } else {
                                // Non-wrap mode: intrinsic width with
                                // no weight, so an unbounded (dialog
                                // horizontal-scroll) parent measures
                                // the full row instead of collapsing
                                // a weighted cell to zero width.
                                Text(
                                    text = line.text,
                                    style = AragentMono.label,
                                    color = syntax.meta,
                                    softWrap = false,
                                )
                            }
                        }
                    } else if (isDiffEllipsisRow(line)) {
                        // Standalone fold marker: a 1dp hairline across
                        // the code column (sign + gutter blank), like
                        // hunk headers and fold gaps.
                        Row(
                            modifier = Modifier
                                .then(if (softWrap) Modifier.fillMaxWidth() else Modifier)
                                .padding(vertical = spacing.dense),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Box(modifier = Modifier.width(codeColumnStart))
                            HorizontalDivider(
                                modifier = if (softWrap) {
                                    Modifier.weight(1f)
                                } else {
                                    Modifier.width(spacing.xxl)
                                },
                                thickness = 1.dp,
                                color = MaterialTheme.colorScheme.outlineVariant,
                            )
                        }
                    } else {
                        val sign = when (line.kind) {
                            DiffKind.Added -> "+"
                            DiffKind.Removed -> "-"
                            DiffKind.Context -> " "
                        }
                        val numberPart = displayNumber.orEmpty()
                        val semanticColor = when (line.kind) {
                            DiffKind.Added -> statusColors.success
                            DiffKind.Removed -> MaterialTheme.colorScheme.error
                            DiffKind.Context -> syntax.output
                        }
                        // Straight 3dp rail on added/removed rows; rows carry
                        // no background tint (foreground-only palette). The
                        // +/- sign still carries the kind.
                        val railColor = when (line.kind) {
                            DiffKind.Added -> stripeColors.diffAdded
                            DiffKind.Removed -> stripeColors.diffRemoved
                            DiffKind.Context -> null
                        }
                        val highlightedLine = highlightedLines.getOrNull(row.sourceIndex)
                        // Changed (Added/Removed) rows visualize
                        // whitespace glyphs span-preservingly (see
                        // visualizeDiffWhitespace); context rows stay
                        // byte-identical to the highlighted text.
                        val baseRowText = if (highlightedLine != null && highlightedLine.length > 1) {
                            highlightedLine.subSequence(1, highlightedLine.length)
                        } else if (line.text.isEmpty() && line.kind != DiffKind.Context) {
                            // Empty changed line: the glyph helper
                            // renders it as a lone line-break mark.
                            AnnotatedString("")
                        } else {
                            AnnotatedString(line.text.ifEmpty { " " })
                        }
                        val rowText = remember(line, highlightedLine) {
                            visualizeDiffWhitespace(baseRowText, line.kind)
                        }
                        Row(
                            modifier = Modifier
                                .then(if (softWrap) Modifier.fillMaxWidth() else Modifier)
                                .then(
                                    if (railColor != null) {
                                        Modifier.verticalStripeRail(
                                            color = railColor,
                                            width = 2.dp,
                                            cornerRadius = 0.dp,
                                        )
                                    } else {
                                        Modifier
                                    },
                                ),
                        ) {
                            Text(
                                text = sign,
                                style = AragentMono.label,
                                color = semanticColor,
                                softWrap = false,
                                modifier = Modifier.width(signWidth),
                            )
                            if (numbered) {
                                Text(
                                    text = numberPart,
                                    style = AragentMono.label,
                                    color = syntax.gutter,
                                    softWrap = false,
                                    textAlign = TextAlign.Start,
                                    modifier = Modifier.width(gutterWidth),
                                )
                            }
                            if (numbered) {
                                Spacer(modifier = Modifier.width(gutterGap))
                            }
                            // Wrapping mode (all tool-card call sites)
                            // keeps the code column; non-wrap mode is
                            // intrinsic-width only (no weight, no
                            // per-row horizontal scroll) so the dialog
                            // horizontal-scroll parent measures full
                            // rows. Sign/gutter stay fixed either way.
                            if (softWrap) {
                                Text(
                                    text = rowText,
                                    style = AragentMono.label,
                                    color = semanticColor,
                                    softWrap = true,
                                    modifier = Modifier.weight(1f),
                                )
                            } else {
                                Text(
                                    text = rowText,
                                    style = AragentMono.label,
                                    color = semanticColor,
                                    softWrap = false,
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

/** Diff-first preview body for a pending tool call (approval card):
 *  synthesized diff when the args describe an edit, else the raw
 *  args under a label. Both forms sit on a tonal [Surface] in ONE
 *  output container (never an Input+Output label pair for the same
 *  payload), so the body wraps, scrolls within [LocalBlockMaxHeight],
 *  and offers the shared full-view viewer. No visible copy button
 *  anywhere in tool UI (owner rule): copying lives only in the
 *  long-press submenu and the full-view header. The `task` approval
 *  preview never opens the generic full view ([canOpenGenericFullView]). */
@Composable
@Suppress("FunctionNaming")
fun ApprovalArgsPreview(
    toolName: String,
    args: String,
    label: String,
    modifier: Modifier = Modifier,
) {
    val factsLabels = rememberDetailsFactsLabels()
    val presentation = remember(toolName, args, factsLabels) {
        buildToolPresentation(
            ToolRun(id = "", name = toolName, args = args, running = false),
            factsLabels = factsLabels,
        )
    }
    val lines = presentation.diffLines
    val diffLanguage = remember(presentation) {
        presentation.editFiles.firstOrNull()?.path ?: presentation.collapsedInput
    }
    var showFull by remember { mutableStateOf(false) }
    val viewerDescription = stringResource(R.string.tool_open_full_view)
    val fullTitle = fullViewHeaderTitle(toolName, label)
    // Write payloads are code, never markdown (mono gate, see
    // [payloadUsesMarkdown]).
    val markdown = payloadUsesMarkdown(
        canonicalToolName = toolIdentity(toolName).canonicalName,
        spec = ToolRendererRegistry.specFor(toolName),
        expandedText = args,
        argsText = args,
    )
    val canOpenFull = approvalPreviewCanOpenFull(
        canonicalToolName = toolIdentity(toolName).canonicalName,
        hasDiff = !lines.isNullOrEmpty(),
        hasArgs = args.isNotEmpty(),
    )
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.surfaceContainerLow,
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            ApprovalPreviewHeaderRow(
                label = label,
                canOpenFull = canOpenFull,
                viewerDescription = viewerDescription,
                onOpenFull = { showFull = true },
            )
            approvalArgsBody(lines = lines, args = args, markdown = markdown, language = diffLanguage)
        }
    }
    if (showFull && canOpenFull) {
        ApprovalFullDialog(
            spec = ApprovalFullSpec(
                toolName = toolName,
                args = args,
                label = label,
                lines = lines,
                diffLanguage = diffLanguage,
                markdown = markdown,
                fullTitle = fullTitle,
            ),
            onDismiss = { showFull = false },
        )
    }
}

/** Label header row of [ApprovalArgsPreview]: tap opens the full
 *  view when allowed; no visible copy button (owner rule). */
@Composable
@Suppress("FunctionNaming")
private fun ApprovalPreviewHeaderRow(
    label: String,
    canOpenFull: Boolean,
    viewerDescription: String,
    onOpenFull: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
            .clip(MaterialTheme.shapes.small)
            .then(
                if (canOpenFull) {
                    Modifier.clickable(
                        onClickLabel = viewerDescription,
                        role = Role.Button,
                    ) { onOpenFull() }
                } else {
                    Modifier
                },
            )
            .padding(start = LocalAragentSpacingTokens.current.md),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.weight(1f),
        )
    }
}

/** Payload for [ApprovalFullDialog] folded into one holder so the
 *  dialog signature stays within parameter limits. */
@Immutable
private data class ApprovalFullSpec(
    val toolName: String,
    val args: String,
    val label: String,
    val lines: List<DiffLine>?,
    val diffLanguage: String,
    val markdown: Boolean,
    val fullTitle: String,
)

/** Full-view dialog for [ApprovalArgsPreview]: diff dialog when diff
 *  lines exist, else the shared [FullViewSheet] (header Copy retained;
 *  no visible copy button in the preview itself). */
@Composable
@Suppress("FunctionNaming")
private fun ApprovalFullDialog(
    spec: ApprovalFullSpec,
    onDismiss: () -> Unit,
) {
    if (!spec.lines.isNullOrEmpty()) {
        FullScreenDialog(
            title = spec.fullTitle,
            closeDescription = stringResource(R.string.diff_close),
            onDismiss = onDismiss,
        ) {
            Box(
                modifier = Modifier.weight(1f).fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(LocalAragentSpacingTokens.current.lg),
            ) {
                CompositionLocalProvider(LocalDiffLanguage provides spec.diffLanguage) {
                    DiffLinesView(lines = spec.lines.orEmpty(), foldContext = false)
                }
            }
        }
    } else {
        FullViewSheet(
            toolTitle = spec.toolName,
            tabs = listOf(
                FullViewTab(
                    title = spec.label,
                    fullPath = spec.label,
                    content = spec.args,
                    language = if (spec.markdown) "markdown" else "",
                    defaultWrap = !fullViewDefaultsNoWrap(spec.toolName),
                ),
            ),
            onDismiss = onDismiss,
        )
    }
}

/** Body of [ApprovalArgsPreview]: synthesized diff lines when present,
 *  else the raw args rendered as markdown or verbatim mono. */
@Composable
private fun approvalArgsBody(
    lines: List<DiffLine>?,
    args: String,
    markdown: Boolean,
    language: String,
) {
    if (!lines.isNullOrEmpty()) {
        OutputBlockSlot(nestedScrollGate = false) {
            CompositionLocalProvider(LocalDiffLanguage provides language) {
                DiffLinesView(lines = lines.orEmpty())
            }
        }
    } else {
        OutputBlockSlot(nestedScrollGate = false) {
            Column(modifier = Modifier.fillMaxWidth()) {
                // Args render as markdown (user QA); ask keeps the
                // verbatim mono preview. Both wrap by width and
                // scroll vertically in the shared bounded body —
                // no horizontal scroll in tool containers (§1.1).
                if (args.isNotEmpty()) {
                    if (!markdown) {
                        SelectionContainer {
                            Text(
                                text = args,
                                style = AragentMono.body,
                                color = MaterialTheme.colorScheme.onSurface,
                                softWrap = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    } else {
                        MarkdownText(text = args, modifier = Modifier.fillMaxWidth())
                    }
                }
            }
        }
    }
}
