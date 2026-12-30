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
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Search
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
import androidx.compose.ui.res.painterResource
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
import dev.aragent.core.ui.FileIcons
import dev.aragent.core.ui.LocalBlockMaxHeight
import dev.aragent.core.ui.verticalStripeRail
import dev.aragent.core.ui.ScrollableBlockBody
import dev.aragent.core.ui.LocalAragentColors
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.tnum
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentCopyButton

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

private const val FULLTEXT_ASCII_LIMIT = 128
private const val FULLTEXT_MEASURE_CANDIDATES = 3
private const val WIDE_GLYPH_WEIGHT = 2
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
private const val TOOL_PRESENTATION_ASYNC_MIN_CHARS = 64 * 1024

private fun toolPresentationPayloadChars(tool: ToolRun): Int =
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
    modifier: Modifier = Modifier,
) {
    if (markdown) {
        MarkdownText(text = text, modifier = modifier)
    } else {
        Text(
            text = text,
            style = AragentMono.label,
            color = MaterialTheme.colorScheme.onSurface,
            softWrap = true,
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

/** Whether an expanded tool card renders the two-compartment command card
 *  (command compartment + output compartment, each with its own icon-only
 *  copy action): shell-family commands only (bash/shell); eval and every
 *  other renderer keep their single input body. Pure for unit tests. */
internal fun usesCommandCompartments(toolName: String): Boolean =
    ToolRendererRegistry.specFor(toolName).commandMode == ToolCommandMode.Shell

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

/** Bash slot-3 text (§6): settled duration only (`131ms`),
 *  `×1   131ms` on failure (three-space air, no dot join); no duration
 *  fact → no slot text. */
internal fun bashCardSlotText(factsLines: List<String>, showErrorBadge: Boolean): String? {
    val duration = factsLines.firstOrNull(::isDurationFact) ?: return null
    val parts = ArrayList<String>()
    if (showErrorBadge) parts += "×1"
    parts += duration
    return parts.joinToString("   ")
}

/** Eval slot-3 text (§6): only non-default facts (language/reset,
 *  duration above 200ms) plus `×` on failure; default `py` and
 *  persistence/exit prose stay hidden. */
internal fun evalCardSlotText(factsLines: List<String>, showErrorBadge: Boolean): String? {
    val parts = ArrayList<String>()
    if (showErrorBadge) parts += "×"
    parts += factsLines.filter { fact ->
        fact.isNotBlank() &&
            !fact.startsWith("exit ") &&
            fact !in setOf("timed out", "cancelled", "persistent")
    }
    return parts.joinToString(" ").takeIf { it.isNotBlank() }
}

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



/** Truncation footer: OMP-style hidden-count label plus a button opening
 *  the full content in an external full-screen view. */
@Composable
private fun TruncatedFooter(label: String, onOpen: () -> Unit) {
    val syntax = LocalToolSyntaxColors.current
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium,
            color = syntax.meta,
            modifier = Modifier.weight(1f),
        )
        IconButton(
            onClick = onOpen,
            modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
        ) {
            Icon(
                imageVector = AragentIcons.AutoMirrored.Outlined.OpenInNew,
                contentDescription = stringResource(R.string.tool_open_full_view),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
            )
        }
    }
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
    val sections = separatorSections.ifEmpty { headerSections }
    val single = trimBlankEdges(body.lines)
    return when {
        sections.isNotEmpty() -> sections
        single.isEmpty() -> emptyList()
        else -> listOf(null to single)
    }
}

/** One tab of a full-text dialog: `label` strip text (`1/3`, file name)
 *  plus the tab body verbatim lines. */
internal data class FullTextTab(val label: String, val title: String, val lines: List<String>)

/** Tabs for a full-text dialog, pure: an explicit input/output pair
 *  wins ([pair] non-null); otherwise multi-file sections become one
 *  tab per file; a single section needs no tabs (`null`). */
internal fun fullTextTabs(
    text: String,
    multiFile: Boolean,
    pair: Pair<List<String>, List<String>>?,
    stackPair: Boolean = false,
): List<FullTextTab>? {
    // Pair labels are placeholders here; the composable localizes
    // them through tool_input/tool_output resources when rendering.
    val sections = if (multiFile && pair == null) {
        splitFullTextSections(text).filter { it.first != null }
    } else {
        emptyList()
    }
    if (pair != null && stackPair) return null
    return when {
        pair != null -> listOfNotNull(
            pair.first.takeIf { it.isNotEmpty() }?.let { FullTextTab(PAIR_INPUT_LABEL, PAIR_INPUT_LABEL, it) },
            pair.second.takeIf { it.isNotEmpty() }?.let { FullTextTab(PAIR_OUTPUT_LABEL, PAIR_OUTPUT_LABEL, it) },
        ).takeIf { it.size == 2 }
        sections.size > 1 -> sections.map { (path, lines) ->
            FullTextTab(
                label = path?.substringAfterLast('/') ?: path.orEmpty(),
                title = path.orEmpty(),
                lines = lines,
            )
        }
        else -> null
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
 *  remaining-width share of the spacer; expanded file-path rows in
 *  the header extra take three shares against one share of facts. */
private const val HEADER_PREVIEW_WEIGHT = 2f
private const val HEADER_PATH_WEIGHT = 3f

/** Tools whose collapsed preview carries the mockup italic `in`
 *  connector (Glob/Grep/AST grep pattern-in-path previews). Bash and
 *  other generic tools render their command preview plain. */
private fun previewUsesItalicInJoiner(toolName: String): Boolean =
    toolName in setOf("glob", "grep", "ast_grep")

private const val PAIR_INPUT_LABEL = "Input"
private const val PAIR_OUTPUT_LABEL = "Output"

/** Position label for the active tab (`2/3`); empty for untabbed dialogs. */
internal fun fullTextTabPosition(active: Int, count: Int): String =
    if (count <= 1) "" else "${active + 1}/$count"

/** External full-screen view of complete untruncated content: virtualized
 *  LazyColumn rows (never one Text over a huge payload), Copy and wrap
 *  toggle in the header. Multi-file content and a tabbed input/output
 *  [pair] render as tabs (position `2/3`, Copy copies the active tab
 *  only); a stacked [pair] renders full-width input/output sections
 *  glued by one edge-to-edge divider, each with its own icon copy
 *  button and selectable text; a single body needs no tabs (§9). */
@Composable
@Suppress("LongMethod", "CyclomaticComplexMethod", "FunctionNaming", "LongParameterList")
private fun FullTextDialog(
    title: String,
    text: String,
    markdown: Boolean,
    multiFile: Boolean = false,
    pair: Pair<List<String>, List<String>>? = null,
    explicitTabs: List<FullTextTab>? = null,
    initialTab: Int = 0,
    stackedPair: Boolean = false,
    headerAction: (@Composable () -> Unit)? = null,
    defaultWrap: Boolean = true,
    onDismiss: () -> Unit,
) {
    var wrap by rememberSaveable(defaultWrap) { mutableStateOf(defaultWrap) }
    val context = LocalContext.current
    val clipboard = LocalClipboardManager.current
    val haptic = LocalHapticFeedback.current
    val copiedLabel = stringResource(R.string.tool_copied)
    val sections = remember(text, multiFile) {
        if (multiFile) splitFullTextSections(text) else listOf(null to splitVerbatimLines(text))
    }
    val tabs = explicitTabs?.takeIf { it.size > 1 } ?: remember(text, multiFile, pair, stackedPair) {
        fullTextTabs(text, multiFile, pair, stackPair = stackedPair)
    }
    var activeTab by remember(tabs?.size ?: 0, initialTab) {
        mutableIntStateOf(initialTab.coerceIn(0, (tabs?.size ?: 1) - 1))
    }
    val activeLines = tabs?.getOrNull(activeTab)?.lines
    // Stacked pairs render both sections with no tab strip (activeLines
    // is null); the dialog-level Copy copies both sections in display
    // order, while each section header copies only its own lines.
    val copyText = activeLines?.joinToString("\n")
        ?: pair?.takeIf { stackedPair }?.let { (input, output) ->
            listOfNotNull(
                input.takeIf { it.isNotEmpty() },
                output.takeIf { it.isNotEmpty() },
            ).flatten().joinToString("\n")
        }
        ?: text
    val lineNumberWidth = LocalAragentDimensTokens.current.iconLg * 2
    val hScroll = rememberScrollState()
    // No-wrap content width from REAL measurement: the 0.601 heuristic
    // cuts wide glyphs (CJK/emoji). Top-3 widest candidate lines by a
    // weight heuristic, measured once; max wins.
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val spacingTokens = LocalAragentSpacingTokens.current
    val nowrapContentWidth = remember(sections, activeLines, measurer, density) {
        val allLines = activeLines ?: sections.flatMap { it.second }
        val candidates = allLines
            .distinct()
            .sortedByDescending { line ->
                line.sumOf { ch -> if (ch.code < FULLTEXT_ASCII_LIMIT) 1 else WIDE_GLYPH_WEIGHT }
            }
            .take(FULLTEXT_MEASURE_CANDIDATES)
        val measured = candidates.maxOfOrNull { line ->
            with(density) {
                measurer.measure(
                    text = AnnotatedString(line.ifEmpty { " " }),
                    style = AragentMono.body,
                    overflow = TextOverflow.Clip,
                    softWrap = false,
                    maxLines = 1,
                    constraints = Constraints(),
                ).size.width.toDp()
            }
        } ?: 0.dp
        measured + lineNumberWidth + spacingTokens.lg * 2
    }
    val pairLines: Pair<List<String>?, List<String>?>? = pair?.let {
        it.first.takeIf { lines -> lines.isNotEmpty() } to it.second.takeIf { lines -> lines.isNotEmpty() }
    }
    // Tabs exist only for file lists (multi read/edit/write/grep).
    // An input/output pair is two sections in one body, split by a
    // divider — never tabs.
    val fileTabs = if (pair != null) null else tabs
    FullScreenDialog(
        title = fileTabs?.getOrNull(activeTab)?.title?.takeIf { it.isNotBlank() } ?: title,
        wrapTitle = true,
        showHeaderDivider = false,
        subtitle = null,
        closeDescription = stringResource(R.string.tool_close_full_view),
        onDismiss = onDismiss,
        headerActions = {
            IconButton(
                onClick = {
                    clipboard.setText(AnnotatedString(copyText))
                    haptic.performHapticFeedback(HapticFeedbackType.Confirm)
                    Toast.makeText(context, copiedLabel, Toast.LENGTH_SHORT).show()
                },
                modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
            ) {
                Icon(
                    imageVector = AragentIcons.Outlined.ContentCopy,
                    contentDescription = stringResource(R.string.full_text_copy),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                )
            }
            if (!markdown && headerAction != null) {
                headerAction.invoke()
            } else if (!markdown) {
                IconButton(
                    onClick = { wrap = !wrap },
                    modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.WrapText,
                        contentDescription = stringResource(R.string.diff_wrap_toggle),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                    )
                }
            }
        },
    ) {
        if (pairLines != null) {
            val pairHScroll = rememberScrollState()
            val density2 = LocalDensity.current
            val spacingPair = LocalAragentSpacingTokens.current
            val pairTextPadding = PaddingValues(
                start = spacingPair.md,
                end = spacingPair.md,
            )
            val pairMeasurer = rememberTextMeasurer()
            val pairContentWidth = remember(
                pairLines, pairMeasurer, density2, wrap,
            ) {
                if (wrap) {
                    0.dp
                } else {
                    val candidates = listOfNotNull(pairLines.first, pairLines.second)
                        .flatten()
                        .distinct()
                        .sortedByDescending { line ->
                            line.sumOf { ch -> if (ch.code < FULLTEXT_ASCII_LIMIT) 1 else WIDE_GLYPH_WEIGHT }
                        }
                        .take(FULLTEXT_MEASURE_CANDIDATES)
                    val measured = candidates.maxOfOrNull { line ->
                        with(density2) {
                            pairMeasurer.measure(
                                text = AnnotatedString(line.ifEmpty { " " }),
                                style = AragentMono.body,
                                overflow = TextOverflow.Clip,
                                softWrap = false,
                                maxLines = 1,
                                constraints = Constraints(),
                            ).size.width.toDp()
                        }
                    } ?: 0.dp
                    measured + spacingPair.md * 2
                }
            }
            BoxWithConstraints(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth(),
            ) {
                val listWidth = if (wrap) {
                    maxWidth
                } else {
                    maxOf(maxWidth, pairContentWidth)
                }
                SelectionContainer {
                    LazyColumn(
                        modifier = Modifier
                            .then(if (wrap) Modifier.fillMaxWidth() else Modifier.horizontalScroll(pairHScroll))
                            .width(listWidth),
                    ) {
                        pairLines.first?.let { inputLines ->
                            item(key = "pair-in-header") {
                                FullTextPairSectionHeader(
                                    label = stringResource(R.string.tool_input),
                                    lines = inputLines,
                                )
                            }
                            itemsIndexed(
                                items = inputLines,
                                key = { index, _ -> "pair-in-$index" },
                            ) { _, line ->
                                FullTextPairRow(
                                    text = line,
                                    wrap = wrap,
                                    textPadding = pairTextPadding,
                                )
                            }
                        }
                        if (pairLines.first != null && pairLines.second != null) {
                            item(key = "pair-divider") {
                                HorizontalDivider(color = MaterialTheme.colorScheme.outline)
                            }
                        }
                        pairLines.second?.let { outputLines ->
                            item(key = "pair-out-header") {
                                FullTextPairSectionHeader(
                                    label = stringResource(R.string.tool_output),
                                    lines = outputLines,
                                    background = MaterialTheme.colorScheme.surfaceContainerLow,
                                )
                            }
                            itemsIndexed(
                                items = outputLines,
                                key = { index, _ -> "pair-out-$index" },
                            ) { _, line ->
                                FullTextPairRow(
                                    text = line,
                                    wrap = wrap,
                                    textPadding = pairTextPadding,
                                    background = MaterialTheme.colorScheme.surfaceContainerLow,
                                )
                            }
                        }
                    }
                }
            }
        } else if (fileTabs != null) {
            FullTextTabStrip(
                tabs = fileTabs,
                active = activeTab,
                onSelect = { activeTab = it },
            )
            HorizontalDivider(
                color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50),
            )
        }
        val showMarkdownBody = markdown && pair == null && pairLines == null
        if (showMarkdownBody) {
            Box(
                modifier = Modifier.weight(1f).fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = LocalAragentSpacingTokens.current.sm),
            ) {
                MarkdownText(
                    text = activeLines?.joinToString("\n") ?: text,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        } else if (pairLines == null && activeLines != null) {
            Box(
                modifier = Modifier.weight(1f).fillMaxWidth()
                    .then(
                        if (wrap) Modifier else Modifier.horizontalScroll(hScroll),
                    ),
            ) {
                SelectionContainer {
                    LazyColumn(
                        modifier = Modifier
                            .then(if (wrap) Modifier.fillMaxWidth() else Modifier.width(nowrapContentWidth))
                            .padding(horizontal = LocalAragentSpacingTokens.current.sm),
                    ) {
                        itemsIndexed(
                            items = activeLines,
                            key = { index, _ -> "t-$activeTab-$index" },
                        ) { index, line ->
                            Row(modifier = Modifier.fillMaxWidth()) {
                                if (tabs != null) {
                                    Text(
                                        text = (index + 1).toString(),
                                        style = AragentMono.body,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant.copy(
                                            alpha = AragentAlpha.alpha60,
                                        ),
                                        softWrap = false,
                                        textAlign = TextAlign.End,
                                        modifier = Modifier
                                            .width(lineNumberWidth)
                                            .padding(end = LocalAragentSpacingTokens.current.sm),
                                    )
                                }
                                Text(
                                    text = line.ifEmpty { " " },
                                    style = AragentMono.body,
                                    color = MaterialTheme.colorScheme.onSurface,
                                    softWrap = wrap,
                                    modifier = Modifier.weight(1f),
                                )
                            }
                        }
                    }
                }
            }
        } else if (pairLines == null) {
            Box(
                modifier = Modifier.weight(1f).fillMaxWidth()
                    .then(
                        if (wrap) Modifier else Modifier.horizontalScroll(hScroll),
                    ),
            ) {
                SelectionContainer {
                    LazyColumn(
                        modifier = Modifier
                            .then(if (wrap) Modifier.fillMaxWidth() else Modifier.width(nowrapContentWidth))
                            .padding(horizontal = LocalAragentSpacingTokens.current.sm),
                    ) {
                        sections.forEachIndexed { sectionIndex, section ->
                            val (title, lines) = section
                            if (title != null) {
                                item(key = "h-$sectionIndex") {
                                    Text(
                                        text = "── $title ──",
                                        style = MaterialTheme.typography.labelMedium,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        softWrap = false,
                                        modifier = Modifier.padding(vertical = LocalAragentSpacingTokens.current.xs),
                                    )
                                }
                            }
                            itemsIndexed(
                                items = lines,
                                key = { index, _ -> "l-$sectionIndex-$index" },
                            ) { index, line ->
                                Row(modifier = Modifier.fillMaxWidth()) {
                                    if (multiFile) {
                                        Text(
                                            text = (index + 1).toString(),
                                            style = AragentMono.body,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant.copy(
                                                alpha = AragentAlpha.alpha60,
                                            ),
                                            softWrap = false,
                                            textAlign = TextAlign.End,
                                            modifier = Modifier
                                                .width(lineNumberWidth)
                                                .padding(end = LocalAragentSpacingTokens.current.sm),
                                        )
                                    }
                                    Text(
                                        text = line.ifEmpty { " " },
                                        style = AragentMono.body,
                                        color = MaterialTheme.colorScheme.onSurface,
                                        softWrap = wrap,
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/** Scrollable tab strip for full-text dialogs (many files scroll
 *  horizontally; the active tab is tinted primary). */
@Composable
@Suppress("FunctionNaming")
private fun FullTextTabStrip(tabs: List<FullTextTab>, active: Int, onSelect: (Int) -> Unit) {
    val spacing = LocalAragentSpacingTokens.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = spacing.md, vertical = spacing.xs),
        horizontalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        tabs.forEachIndexed { index, tab ->
            val selected = index == active
            Column(
                modifier = Modifier
                    .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
                    .clickable { onSelect(index) }
                    .padding(horizontal = spacing.sm, vertical = spacing.xs),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Bottom,
            ) {
                Text(
                    text = tab.label,
                    style = MaterialTheme.typography.labelLarge,
                    color = if (selected) {
                        MaterialTheme.colorScheme.onSurface
                    } else {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    },
                    softWrap = false,
                )
                Spacer(modifier = Modifier.height(spacing.xxs))
                Box(
                    modifier = Modifier
                        .height(3.dp)
                        .fillMaxWidth()
                        .background(
                            if (selected) MaterialTheme.colorScheme.onSurface else Color.Transparent,
                        ),
                )
            }
        }
    }
}

/** Section header for a stacked input/output pair: localized label plus
 *  its own Copy button that copies exactly that section's lines. */
@Composable
@Suppress("FunctionNaming")
private fun FullTextPairSectionHeader(
    label: String,
    lines: List<String>,
    background: Color? = null,
) {
    val context = LocalContext.current
    val clipboard = LocalClipboardManager.current
    val haptic = LocalHapticFeedback.current
    val copiedLabel = stringResource(R.string.tool_copied)
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .then(if (background != null) Modifier.background(background) else Modifier)
            .padding(start = spacing.md, end = spacing.xs),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            softWrap = false,
            modifier = Modifier.weight(1f),
        )
        IconButton(
            onClick = {
                clipboard.setText(AnnotatedString(lines.joinToString("\n")))
                haptic.performHapticFeedback(HapticFeedbackType.Confirm)
                Toast.makeText(context, copiedLabel, Toast.LENGTH_SHORT).show()
            },
            modifier = Modifier.size(dimens.touchTarget),
        ) {
            Icon(
                imageVector = AragentIcons.Outlined.ContentCopy,
                contentDescription = "$label ${stringResource(R.string.full_text_copy)}",
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(dimens.iconMd),
            )
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun FullTextPairRow(
    text: String,
    wrap: Boolean,
    textPadding: PaddingValues,
    background: Color? = null,
) {
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .then(
                if (background != null) Modifier.background(background) else Modifier,
            ),
    ) {
        Text(
            text = text.ifEmpty { " " },
            style = AragentMono.body,
            color = MaterialTheme.colorScheme.onSurface,
            softWrap = wrap,
            modifier = Modifier.padding(textPadding),
        )
    }
}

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

/** Inline error excerpt under a collapsed failed tool row: 2dp red
 *  rail, up to three error lines, and an icon-only copy action. */
@Composable
@Suppress("FunctionNaming")
private fun InlineErrorExcerpt(
    lines: List<String>,
    copyDescription: String,
    onCopy: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(top = spacing.xs, end = spacing.xs)
            .height(IntrinsicSize.Min),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .width(spacing.xxs)
                .fillMaxHeight()
                .background(MaterialTheme.colorScheme.error.copy(alpha = AragentAlpha.alpha75)),
        )
        Column(
            modifier = Modifier
                .weight(1f)
                .padding(start = spacing.sm),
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
        IconButton(
            onClick = onCopy,
            modifier = Modifier.size(dimens.chip),
        ) {
            Icon(
                imageVector = AragentIcons.Outlined.ContentCopy,
                contentDescription = copyDescription,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(dimens.iconSm),
            )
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
    headerExternalAction: (() -> Unit)? = null,
    expandStateDescription: String? = null,
    collapsedInput: (@Composable () -> Unit)? = null,
    expandedInput: (@Composable () -> Unit)? = null,
    expandedOutput: (@Composable () -> Unit)? = null,
) {
    val hasExpandable = collapsedInput != null || expandedInput != null || expandedOutput != null
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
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
                .then(
                    if (hasExpandable) {
                        Modifier.combinedClickable(
                            onClick = onToggle,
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
            if (expanded && headerExternalAction != null) {
                IconButton(
                    onClick = headerExternalAction,
                    modifier = Modifier.size(dimens.touchTarget),
                ) {
                    Icon(
                        imageVector = AragentIcons.AutoMirrored.Outlined.OpenInNew,
                        contentDescription = stringResource(R.string.tool_open_full_view),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(dimens.iconSm),
                    )
                }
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
                    onClick = onToggle,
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
                top = if (compactHeader) 0.dp else spacing.sm,
                bottom = if (compactHeader || expanded) 0.dp else spacing.sm,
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

/** Expanded plain/markdown text body: wraps by width and vertically
 *  scrolls within [LocalBlockMaxHeight] (core/ui threshold gate);
 *  the viewer button draws top-end whenever [onViewerClick] is
 *  non-null. No horizontal scroll, no line-cap truncation. */
@Composable
internal fun TextBlockBody(
    text: String,
    color: Color,
    modifier: Modifier = Modifier,
    style: TextStyle = AragentMono.label,
    markdown: Boolean = false,
    fontStyle: FontStyle = FontStyle.Normal,
    followTail: Boolean = false,
    initialScrollToBottom: Boolean = false,
    viewerContentDescription: String? = null,
    onViewerClick: (() -> Unit)? = null,
    softFollow: Boolean = false,
    previewOnly: Boolean = false,
    onPreviewClick: (() -> Unit)? = null,
    stateKey: Any? = null,
) {
    if (text.isEmpty()) return
    ScrollableBlockBody(
        modifier = modifier.fillMaxWidth(),
        expanded = true,
        maxHeight = LocalBlockMaxHeight.current,
        initialScrollToBottom = initialScrollToBottom,
        followTail = followTail,
        viewerContentDescription = viewerContentDescription,
        onViewerClick = onViewerClick,
        fadeColor = MaterialTheme.colorScheme.background,
        softFollow = softFollow,
        previewOnly = previewOnly,
        onPreviewClick = onPreviewClick,
        stateKey = stateKey,
    ) {
        if (markdown) {
            MarkdownText(text = text, modifier = Modifier.fillMaxWidth())
        } else {
            SelectionContainer {
                Text(
                    text = text,
                    style = style.copy(fontStyle = fontStyle),
                    color = color,
                    softWrap = true,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }
    }
}

/** Expanded Bash command compartment: rounded tonal container holding the
 *  verbatim command (bounded vertical scroll) with its own icon-only copy
 *  action. The output compartment below renders its own copy action via
 *  [OutputBlockSlot] `copyText`; together they form the two-compartment
 *  expanded command card. */
@Composable
@Suppress("FunctionNaming", "NestedBlockDepth")
private fun BashCommandCompartment(
    command: String,
    copyDescription: String,
    stateKey: Any?,
    modifier: Modifier = Modifier,
) {
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    val fill = MaterialTheme.colorScheme.surfaceContainerLow
    BlockSlot(
        role = BlockRole.Output,
        modifier = modifier.fillMaxWidth(),
        contentPadding = PaddingValues(
            start = spacing.md,
            end = spacing.xs,
            top = spacing.xs,
            bottom = spacing.sm,
        ),
        containerFill = fill,
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.Top,
        ) {
            SelectionContainer(modifier = Modifier.weight(1f)) {
                ScrollableBlockBody(
                    modifier = Modifier.fillMaxWidth(),
                    maxHeight = LocalBlockMaxHeight.current,
                    fadeColor = fill,
                    stateKey = stateKey,
                ) {
                    Text(
                        text = command,
                        style = AragentMono.body,
                        color = MaterialTheme.colorScheme.onSurface,
                        softWrap = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
            AragentCopyButton(
                text = command,
                contentDescription = copyDescription,
                copiedDescription = stringResource(R.string.tool_copied),
                modifier = Modifier.size(dimens.chip),
            )
        }
    }
}

/** One Output slot: [BlockSlot] (Output) + [ScrollableBlockBody]
 *  around arbitrary expanded content (diff, grep groups, todo list,
 *  ask answers, …). The slot paints the visible tonal
 *  `surfaceContainerHigh` background by default (callers pass
 *  [containerFill] transparent explicitly). When [copyText] is non-empty
 *  an icon-only copy action renders in the compartment's top-end header
 *  row (the command-card output compartment). The viewer button draws
 *  top-end when the content overflows or [forceViewer] is set (read
 *  cards always offer the external-open control); tapping the body never
 *  opens it. */
@Composable
@Suppress("LongParameterList", "FunctionNaming", "LongMethod")
internal fun OutputBlockSlot(
    modifier: Modifier = Modifier,
    followTail: Boolean = false,
    initialScrollToBottom: Boolean = false,
    nestedScrollGate: Boolean = true,
    containerFill: Color? = null,
    forceViewer: Boolean = false,
    viewerContentDescription: String? = null,
    onViewerClick: (() -> Unit)? = null,
    truncated: Boolean = false,
    softFollow: Boolean = false,
    previewOnly: Boolean = false,
    onPreviewClick: (() -> Unit)? = null,
    stateKey: Any? = null,
    failed: Boolean = false,
    copyText: String? = null,
    copyDescription: String? = null,
    content: @Composable () -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    // Package 9 (owner): failed output paints errSurface; body text
    // stays primary (header red per package 3).
    val slotFill = containerFill ?: if (failed) {
        dev.aragent.core.ui.LocalAragentColors.current.errSurface
    } else {
        MaterialTheme.colorScheme.surfaceContainerLowest
    }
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
            top = if (copyText.isNullOrEmpty()) spacing.md else spacing.xs,
            bottom = spacing.md,
        ),
        containerFill = slotFill,
    ) {
        if (!copyText.isNullOrEmpty()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(bottom = spacing.xxs),
                horizontalArrangement = Arrangement.End,
            ) {
                AragentCopyButton(
                    text = copyText,
                    contentDescription = copyDescription ?: stringResource(R.string.tool_copy_output),
                    copiedDescription = stringResource(R.string.tool_copied),
                    modifier = Modifier.size(dimens.chip),
                )
            }
        }
        ScrollableBlockBody(
            modifier = Modifier.fillMaxWidth(),
            expanded = true,
            maxHeight = LocalBlockMaxHeight.current,
            initialScrollToBottom = initialScrollToBottom,
            followTail = followTail,
            nestedScrollGate = nestedScrollGate,
            truncated = truncated,
            forceViewer = forceViewer,
            viewerContentDescription = viewerContentDescription,
            onViewerClick = onViewerClick,
            fadeColor = fadeColor,
            softFollow = softFollow,
            previewOnly = previewOnly,
            onPreviewClick = onPreviewClick,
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

/** 14dp file-type icon for a path (Material Icon Theme MIT drawable,
 *  explicit SVG colors so tint stays Unspecified). */
@Composable
private fun filePathIcon(path: String, modifier: Modifier = Modifier) {
    if (path.isBlank()) return
    Icon(
        painter = painterResource(FileIcons.drawableForPath(path)),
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
    var diffWrap by rememberSaveable(tool.id + "-diffwrap") { mutableStateOf(true) }
    var writeFullContent by rememberSaveable(tool.id + "-writefull") { mutableStateOf<String?>(null) }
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
    // while the refusal reason still renders in monochrome below.
    val failed = (tool.isError || presentation.detailsFailed) && !denied
    val showErrorBadge = failed && !tool.isBenignSkip()
    val statusKind = toolStatusKind(tool, presentation.detailsFailed)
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
    val stripeColors = LocalAragentStripeColors.current
    val spacing = LocalAragentSpacingTokens.current
    val clipboard = LocalClipboardManager.current
    val haptic = LocalHapticFeedback.current
    val errorBadgeText = stringResource(R.string.tool_error)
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
    val writeLineCount = remember(presentation.writeFiles, writeContent) {
        val fromFiles = writeLineCountOf(presentation.writeFiles)
        if (isSingleWrite && writeContent != null) {
            maxOf(fromFiles, splitVerbatimLines(writeContent).size)
        } else {
            fromFiles
        }
    }
    val overallStats = diffStatsOf(presentation.diffLines)
    val multiStats = if (useMultiEdit) {
        val summed = presentation.editFiles.fold(DiffStats(0, 0)) { acc, file ->
            DiffStats(acc.added + file.stats.added, acc.removed + file.stats.removed)
        }
        if (summed.added <= 0 && summed.removed <= 0) overallStats else summed
    } else {
        overallStats
    }
    val singleEditPath = if (canonicalToolName == "ast_edit") {
        presentation.targetLine.ifBlank { presentation.collapsedInput }
    } else {
        presentation.collapsedInput.ifBlank {
            presentation.targetLine.substringBefore("; ").substringBefore(" (+").trim()
        }
    }
    val isCommandOutput = spec.commandMode != ToolCommandMode.None
    val isShellCard = usesCommandCompartments(canonicalToolName)
    val collapsedText = collapsedContainerText(canonicalToolName, presentation)
        .let { if (isCommandOutput) stripCommandPseudoPrompt(it) else it }
    val expandedText = expandedInputText(canonicalToolName, presentation)
        .let { if (isCommandOutput) stripCommandPseudoPrompt(it) else it }
    val hasGenericInput = !isRead && !isTodo && !isEditFamily && !isAsk
    // Write/eval code renders verbatim mono (never the proportional
    // markdown path); think renders plain italic text.
    val inputMarkdown = payloadUsesMarkdown(
        canonicalToolName = canonicalToolName,
        spec = spec,
        expandedText = expandedText,
        argsText = presentation.argsText,
    )
    val containerColor = if (statusKind == ToolStatusKind.Pending) {
        MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60)
    } else {
        MaterialTheme.colorScheme.onSurface
    }
    val titleColor = toolTitleColor(
        statusKind = statusKind,
        titleItalic = spec.titleItalic,
        syntax = syntax,
        pendingColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60),
        mutedColor = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    // No trailing colon after the tool name (Write/xd resolve alike).
    val headerTitle = presentation.headerName.removeSuffix(":").ifBlank { displayName }
    // Compact header meta restored from the pre-unification header:
    // Meta tokens (glob count, grep matches/skipped labels) plus any
    // Value token the collapsed container does not already show
    // (search-tool paths, per spec.showHeaderValueTokens), plus the
    // shell `cd <dir> &&` prefix from commandCwd (shell tools only).
    // Meta folds INTO the fixed facts text (same single-line clipped
    // slot after the title): counters stay fixed-width in the header
    // row while the weighted collapsed preview absorbs the remaining
    // width and ellipsizes at the slot edge.
    val suppressHeaderMeta = isRead || isTodo || isEditFamily || isWriteCard
    val headerMetaText = if (suppressHeaderMeta) {
        null
    } else {
        val parts = ArrayList<String>()
        if (presentation.commandCwd.isNotBlank()) {
            parts += "cd ${presentation.commandCwd} &&"
        }
        for (token in presentation.headerTokens) {
            when (token.kind) {
                HeaderTokenKind.Meta -> token.text.takeIf { it.isNotBlank() }?.let { parts += it }
                HeaderTokenKind.Value -> {
                    val showToken = spec.showHeaderValueTokens &&
                        token.text.isNotBlank() && token.text !in collapsedText
                    if (showToken) {
                        parts += token.text
                    }
                }
            }
        }
        parts.joinToString(" ").takeIf { it.isNotBlank() }
    }
    val readTargetLines = presentation.readTargets.ifEmpty {
        listOfNotNull(presentation.readBodyLine.takeIf { it.isNotBlank() })
    }
    // Read/edit-family headers suppress generic facts (file count /
    // `N modified` + diff stats live in headerExtra); their compact
    // details facts (notes count, failed/applied, parse errors, …)
    // still surface here. Todo progress stays headerExtra-only.
    // Multi-read puts its file count in the facts slot (slot3); a
    // single read has no count (range rides the target).
    val baseFactsText = when {
        isTodo -> null
        // Cards+Cleanup (package 4): Ask slot3 empty per mockup.
        isAsk -> null
        isRead -> readTargetLines.size.takeIf { it > 1 }?.toString()
        isEditFamily -> presentation.detailsFacts.joinToString(" ").takeIf { it.isNotBlank() }
        isWriteCard -> if (isSingleWrite && presentation.xdDevice == null) {
            writeLineCount.takeIf { it > 0 }?.let(::lineCountLabel)
        } else {
            null
        }
        spec.commandMode == ToolCommandMode.Shell ->
            bashCardSlotText(presentation.factsLines, showErrorBadge)
        spec.commandMode == ToolCommandMode.Eval ->
            evalCardSlotText(presentation.factsLines, showErrorBadge)
        else -> {
            val facts = presentation.factsLines.joinToString(" ").takeIf { it.isNotBlank() }
            listOfNotNull(headerMetaText, facts).joinToString(" ").takeIf { it.isNotBlank() }
        }
    }
    val factsText = if (denied) {
        listOfNotNull(TOOL_DENIED_STATUS_LABEL, baseFactsText?.takeIf { it.isNotBlank() })
            .joinToString(" ")
    } else {
        baseFactsText
    }
    // Pre-diff preamble (ast_edit staging prose etc.): the diff
    // rendering itself is deduped out of primaryText by presentation.
    val preDiffText = if (isEditFamily && !presentation.diffLines.isNullOrEmpty()) {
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
    val previewLong = remember(outputFullText, tool.running) {
        !tool.running && isLongOutputPreview(outputFullText)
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
    val outputCopyDescription = stringResource(R.string.tool_copy_output)
    val shellOutputCopyText = if (isShellCard) menuOutputText.takeIf { it.isNotEmpty() } else null
    val hasOutput = (when {
        denied -> errorText.isNotBlank()
        isAsk -> presentation.primaryText.isNotBlank()
        failed -> errorText.isNotBlank()
        isWriteMulti -> presentation.writeFiles.any { it.content.isNotEmpty() }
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
    val inputTitle = stringResource(R.string.tool_full_view_title, displayName, stringResource(R.string.tool_args))
    val viewerDescription = stringResource(R.string.tool_open_full_view)
    val overallLineNumbers = remember(presentation.diffLines) { diffLineNumbers(presentation.diffLines.orEmpty()) }
    val editPathRow: @Composable (Boolean) -> Unit = { showIcon ->
        EditPathRow(
            path = singleEditPath,
            stats = overallStats,
            staged = showsStagedDiffChip(presentation.isStaged, overallStats),
            showIcon = showIcon,
        )
    }
    val singleWritePathRow: @Composable (Modifier) -> Unit = { rowModifier ->
        Row(
            modifier = rowModifier,
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(spacing.sm),
        ) {
            if (singleWritePath.isNotBlank()) {
                StartTruncatingPathText(
                    path = singleWritePath,
                    modifier = Modifier.weight(1f, fill = false),
                )
            }
            if (presentation.xdDevice != null) {
                when {
                    denied -> Text(
                        text = TOOL_DENIED_STATUS_LABEL,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        softWrap = false,
                        maxLines = 1,
                    )
                    failed -> Unit
                    overallStats.added > 0 || overallStats.removed > 0 -> DiffStatsText(
                        stats = overallStats,
                        staged = showsStagedDiffChip(presentation.isStaged, overallStats),
                    )
                    else -> Text(
                        text = "✓",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        softWrap = false,
                        maxLines = 1,
                    )
                }
            }
        }
    }
    val collapsedInputContent: (@Composable () -> Unit)? = when {
        isTodo || isRead || useMultiEdit -> null
        isWriteMulti || isSingleWrite -> null
        isEditFamily -> ({ editPathRow(false) })
        collapsedText.isNotBlank() -> ({
            if (canonicalToolName == "write") {
                StartTruncatingPathText(path = collapsedText)
            } else if (canonicalToolName == "glob") {
                OneLinePreviewText(
                    text = collapsedText,
                    color = containerColor,
                    italicInJoiner = previewUsesItalicInJoiner(canonicalToolName),
                )
            } else {
                OneLinePreviewText(
                    text = collapsedText,
                    color = containerColor,
                    italicInJoiner = previewUsesItalicInJoiner(canonicalToolName),
                )
            }
        })
        else -> null
    }
    val expandedInputContent: (@Composable () -> Unit)? = when {
        isAsk -> null
        useMultiEdit -> null
        isEditFamily -> ({ editPathRow(true) })
        isWriteMulti -> ({
            // Cards+Cleanup (package 4): per-file accordions like
            // multi-edit, with numbered content lines like single write.
            var collapsedWriteFiles by remember(tool.id) { mutableStateOf<Set<String>>(emptySet()) }
            Column(modifier = Modifier.fillMaxWidth()) {
                presentation.writeFiles.forEachIndexed { index, file ->
                    if (index > 0) {
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(LocalAragentSpacingTokens.current.md),
                        )
                        HorizontalDivider(
                            color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50),
                            thickness = 1.dp,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(LocalAragentSpacingTokens.current.sm),
                        )
                    }
                    val fileExpanded = editFileExpanded(
                        path = file.path,
                        collapsed = collapsedWriteFiles,
                    )
                    Column(modifier = Modifier.fillMaxWidth()) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(MaterialTheme.colorScheme.surfaceContainerLow)
                                .clickable {
                                    collapsedWriteFiles = collapsedEditFilesAfter(
                                        current = collapsedWriteFiles,
                                        path = file.path,
                                        expanded = !fileExpanded,
                                    )
                                }
                                .padding(
                                    horizontal = LocalAragentSpacingTokens.current.md,
                                    vertical = LocalAragentSpacingTokens.current.sm,
                                ),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                        ) {
                            filePathIcon(file.path)
                            StartTruncatingPathText(path = file.path, modifier = Modifier.weight(1f))
                            ChevronGlyph(expanded = fileExpanded)
                        }
                        if (fileExpanded && file.content.isNotEmpty()) {
                            OutputBlockSlot(
                                truncated = tool.truncated,
                                followTail = tool.running,
                                initialScrollToBottom = tool.running,
                                softFollow = tool.running,
                                previewOnly = !tool.running && isLongOutputPreview(file.content),
                                onPreviewClick = { writeFullPath = file.path },
                                stateKey = "${tool.id}:${file.path}",
                            ) {
                                val writeLines = remember(file.content) { splitVerbatimLines(file.content) }
                                val gutterWidth = rememberLineNumberGutterWidth(writeLines.size)
                                Column(modifier = Modifier.fillMaxWidth()) {
                                    writeLines.forEachIndexed { lineIndex, line ->
                                        Row(modifier = Modifier.fillMaxWidth()) {
                                            Text(
                                                text = (lineIndex + 1).toString(),
                                                style = AragentMono.label,
                                                color = syntax.gutter,
                                                softWrap = false,
                                                textAlign = TextAlign.End,
                                                modifier = Modifier.width(gutterWidth),
                                            )
                                            Spacer(modifier = Modifier.width(LocalAragentSpacingTokens.current.dense))
                                            Text(
                                                text = line.ifEmpty { " " },
                                                style = AragentMono.label,
                                                color = MaterialTheme.colorScheme.onSurface,
                                                softWrap = true,
                                                modifier = Modifier.weight(1f),
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        })
        isSingleWrite -> ({ singleWritePathRow(Modifier.fillMaxWidth()) })
        isShellCard && expandedText.isNotBlank() -> ({
            BashCommandCompartment(
                command = expandedText,
                copyDescription = stringResource(R.string.tool_copy_input),
                stateKey = tool.id,
            )
        })
        hasGenericInput && expandedText.isNotBlank() -> ({
            TextBlockBody(
                text = expandedText,
                color = MaterialTheme.colorScheme.onSurface,
                markdown = inputMarkdown,
                fontStyle = if (spec.titleItalic) FontStyle.Italic else FontStyle.Normal,
                followTail = tool.running,
                initialScrollToBottom = tool.running,
                softFollow = tool.running,
                stateKey = tool.id,
            )
        })
        else -> null
    }
    val expandedOutputContent: (@Composable () -> Unit)? = if (!hasOutput) {
        ({
            OutputBlockSlot(truncated = tool.truncated, failed = failed, softFollow = tool.running) {
                // Owner plan: empty body + warnings renders warnings
                // directly, no "No output" placeholder + divider.
                if (presentation.warnings.lines.isNotEmpty() && !tool.running) {
                    Text(
                        text = presentation.warnings.lines.joinToString("\n"),
                        style = AragentMono.label,
                        color = MaterialTheme.colorScheme.onSurface,
                        softWrap = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                } else Text(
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
                    softWrap = true,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        })
    } else {
        ({
            when {
                denied -> {
                    OutputBlockSlot(
                        truncated = tool.truncated,
                        softFollow = tool.running,
                        previewOnly = previewLong,
                        onPreviewClick = { showOutputFull = true },
                        stateKey = tool.id,
                        copyText = shellOutputCopyText,
                        copyDescription = outputCopyDescription,
                    ) {
                        Text(
                            text = errorText.ifEmpty { " " },
                            style = AragentMono.label,
                            color = MaterialTheme.colorScheme.onSurface,
                            softWrap = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
                isAsk -> {
                    OutputBlockSlot(truncated = tool.truncated, failed = failed,
                        softFollow = tool.running,
                        stateKey = tool.id,
                    ) {
                        Column(
                            modifier = Modifier.fillMaxWidth(),
                            verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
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
                                                    val padH = LocalAragentSpacingTokens.current.sm
                                                    val padV = LocalAragentSpacingTokens.current.xxs
                                                    Modifier
                                                        .clip(RoundedCornerShape(6.dp))
                                                        .background(MaterialTheme.colorScheme.surfaceContainerLow)
                                                        .padding(horizontal = padH, vertical = padV)
                                                } else {
                                                    Modifier.padding(horizontal = LocalAragentSpacingTokens.current.sm)
                                                },
                                            ),
                                    ) {
                                        Text(
                                            text = line,
                                            style = AragentMono.label.copy(
                                                fontWeight = if (isSelected) {
                                                    FontWeight.SemiBold
                                                } else {
                                                    FontWeight.Normal
                                                },
                                                color = if (line in askHintSet) {
                                                    syntax.meta
                                                } else {
                                                    MaterialTheme.colorScheme.onSurface
                                                },
                                            ),
                                            softWrap = true,
                                            modifier = Modifier.fillMaxWidth(),
                                        )
                                    }
                                }
                        }
                    }
                }
                failed -> {
                    Box(modifier = Modifier.fillMaxWidth()) {
                        OutputBlockSlot(truncated = tool.truncated, failed = failed,
                            followTail = tool.running,
                            initialScrollToBottom = tool.running,
                            softFollow = tool.running,
                            previewOnly = previewLong,
                            onPreviewClick = { showOutputFull = true },
                            stateKey = tool.id,
                            copyText = shellOutputCopyText,
                            copyDescription = outputCopyDescription,
                        ) {
                            Text(
                                text = errorText.ifEmpty { " " },
                                style = AragentMono.label,
                                color = syntax.error,
                                softWrap = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                        // Cards+Cleanup (owner): no extra 1dp error frame —
                        // the errSurface fill and red text carry the failure.
                    }
                }
                useMultiEdit -> {
                    if (preDiffText != null) {
                        OutputBlockSlot(truncated = tool.truncated, failed = failed, softFollow = tool.running) {
                            Text(
                                text = preDiffText,
                                style = AragentMono.label,
                                color = MaterialTheme.colorScheme.onSurface,
                                softWrap = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                    presentation.editFiles.forEachIndexed { fileIndex, file ->
                        val fileLines = file.diffLines
                        val fileLineNumbers = remember(fileLines) { diffLineNumbers(fileLines.orEmpty()) }
                        // Per-file sections in one flat body: a 1dp divider
                        // between files, path row without a second chevron
                        // (the header chevron toggles the whole card), and
                        // the diff in its own tonal output container with
                        // only the standard green/red row stripes.
                        if (fileIndex > 0) {
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(LocalAragentSpacingTokens.current.md),
                            )
                            HorizontalDivider(
                                color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50),
                                thickness = 1.dp,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(LocalAragentSpacingTokens.current.sm),
                            )
                        }
                        Column(modifier = Modifier.fillMaxWidth()) {
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .background(MaterialTheme.colorScheme.surfaceContainerLow)
                                    .padding(
                                        horizontal = LocalAragentSpacingTokens.current.md,
                                        vertical = LocalAragentSpacingTokens.current.sm,
                                    ),
                            ) {
                                EditPathRow(
                                    path = file.path,
                                    stats = file.stats,
                                    staged = showsStagedDiffChip(presentation.isStaged, file.stats),
                                )
                            }
                            if (!fileLines.isNullOrEmpty()) {
                                OutputBlockSlot(truncated = tool.truncated, failed = failed,
                                    softFollow = tool.running,
                                    viewerContentDescription = viewerDescription,
                                    onViewerClick = { multiDiffPath = file.path },
                                ) {
                                    DiffLinesView(
                                        lines = fileLines,
                                        foldContext = !tool.running,
                                        softWrap = true,
                                        lineNumbers = fileLineNumbers,
                                    )
                                }
                            }
                        }
                    }
                }
                !isWriteCard && !presentation.diffLines.isNullOrEmpty() -> {
                    if (preDiffText != null) {
                        OutputBlockSlot(truncated = tool.truncated, failed = failed, softFollow = tool.running) {
                            Text(
                                text = preDiffText,
                                style = AragentMono.label,
                                color = MaterialTheme.colorScheme.onSurface,
                                softWrap = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                    val diffLines = presentation.diffLines.orEmpty()
                    OutputBlockSlot(truncated = tool.truncated, failed = failed,
                        softFollow = tool.running,
                        viewerContentDescription = viewerDescription,
                        onViewerClick = { diffDialogPath = singleEditPath },
                    ) {
                        DiffLinesView(
                            lines = diffLines,
                            foldContext = !tool.running,
                            gapExpanded = diffGapExpanded,
                            onGapExpanded = { index ->
                                diffGapExpanded = diffGapExpanded +
                                    (index to ((diffGapExpanded[index] ?: 0) + DIFF_GAP_EXPAND_STEP))
                            },
                            softWrap = true,
                            lineNumbers = overallLineNumbers,
                        )
                    }
                }
                presentation.grepGroups.isNotEmpty() -> {
                    OutputBlockSlot(truncated = tool.truncated, failed = failed,
                        softFollow = tool.running,
                        previewOnly = previewLong,
                        onPreviewClick = {
                            if (presentation.grepGroups.size > 1) showGrepFull = true else showOutputFull = true
                        },
                        stateKey = tool.id,
                    ) {
                        Column(modifier = Modifier.fillMaxWidth()) {
                            GrepGroupsView(
                                groups = presentation.grepGroups,
                                // Cards+Cleanup (package 4): meta warn
                                // lines render inline as muted italic
                                // trailer (mockup .out-warn), not only
                                // in the full-text dialog.
                                trailer = presentation.grepTrailer,
                                query = presentation.grepQuery,
                                color = MaterialTheme.colorScheme.onSurface,
                                searchPath = presentation.grepPath,
                            )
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
                }
                isRead && readTargetLines.size > 1 -> {
                    OutputBlockSlot(truncated = tool.truncated, failed = failed,
                        forceViewer = true,
                        softFollow = tool.running,
                        stateKey = tool.id,
                    ) {
                        Column(modifier = Modifier.fillMaxWidth()) {
                            readTargetLines.forEach { line ->
                                val length = readTargetLength(line)
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                                ) {
                                    filePathIcon(line)
                                    Text(
                                        text = line,
                                        style = AragentMono.label,
                                        color = MaterialTheme.colorScheme.onSurface,
                                        softWrap = true,
                                        modifier = Modifier.weight(1f),
                                    )
                                    if (length != null) {
                                        AragentPill(text = lineCountLabel(length))
                                    }
                                }
                            }
                            readErrorLines.forEach { line ->
                                Text(
                                    text = line,
                                    style = AragentMono.label,
                                    color = MaterialTheme.colorScheme.error,
                                    softWrap = true,
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(top = LocalAragentSpacingTokens.current.xs),
                                )
                            }
                        }
                    }
                }
                isRead -> {
                    val readBodyText = presentation.primaryText
                    OutputBlockSlot(truncated = tool.truncated, failed = failed,
                        softFollow = tool.running,
                        previewOnly = previewLong,
                        onPreviewClick = { showReadFull = true },
                        stateKey = tool.id,
                    ) {
                        Column(modifier = Modifier.fillMaxWidth()) {
                            if (readBodyText.isNotBlank()) {
                                Text(
                                    text = readBodyText,
                                    style = AragentMono.label,
                                    color = MaterialTheme.colorScheme.onSurface,
                                    softWrap = true,
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            }
                            readErrorLines.forEach { line ->
                                Text(
                                    text = line,
                                    style = AragentMono.label,
                                    color = MaterialTheme.colorScheme.error,
                                    softWrap = true,
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(top = LocalAragentSpacingTokens.current.xs),
                                )
                            }
                        }
                    }
                }
                isTodo -> {
                    OutputBlockSlot(truncated = tool.truncated, failed = failed,
                        stateKey = tool.id,
                    ) {
                        TodoBodyView(
                            presentation = presentation,
                            color = MaterialTheme.colorScheme.onSurface,
                            dialogTitle = outputTitle,
                        )
                    }
                }
                isSingleWrite && writeContent != null -> {
                    val content = writeContent
                    val writePreviewLong = !tool.running && isLongOutputPreview(content)
                    OutputBlockSlot(truncated = tool.truncated, failed = failed,
                        followTail = tool.running,
                        initialScrollToBottom = tool.running,
                        softFollow = tool.running,
                        previewOnly = writePreviewLong,
                        onPreviewClick = { writeFullContent = content },
                        stateKey = tool.id,
                    ) {
                        val writeLines = remember(content) { splitVerbatimLines(content) }
                        val gutterWidth = rememberLineNumberGutterWidth(writeLines.size)
                        Column(modifier = Modifier.fillMaxWidth()) {
                            writeLines.forEachIndexed { index, line ->
                                Row(modifier = Modifier.fillMaxWidth()) {
                                    Text(
                                        text = (index + 1).toString(),
                                        style = AragentMono.label,
                                        color = syntax.gutter,
                                        softWrap = false,
                                        textAlign = TextAlign.End,
                                        modifier = Modifier.width(gutterWidth),
                                    )
                                    Spacer(modifier = Modifier.width(LocalAragentSpacingTokens.current.dense))
                                    Text(
                                        text = line.ifEmpty { " " },
                                        style = AragentMono.label,
                                        color = MaterialTheme.colorScheme.onSurface,
                                        softWrap = true,
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                            }
                        }
                    }
                }
                webSources.isNotEmpty() -> {
                    OutputBlockSlot(truncated = tool.truncated, failed = failed,
                        softFollow = tool.running,
                        stateKey = tool.id,
                    ) {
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
                }
                presentation.primaryText.isNotEmpty() -> {
                    OutputBlockSlot(truncated = tool.truncated, failed = failed,
                        followTail = tool.running,
                        initialScrollToBottom = tool.running,
                        softFollow = tool.running,
                        previewOnly = previewLong,
                        onPreviewClick = { showOutputFull = true },
                        stateKey = tool.id,
                        copyText = shellOutputCopyText,
                        copyDescription = outputCopyDescription,
                    ) {
                        Column(modifier = Modifier.fillMaxWidth()) {
                            taskReportBody(
                                text = presentation.primaryText,
                                markdown = taskReportUsesMarkdown(canonicalToolName, tool.running, failed),
                                modifier = Modifier.fillMaxWidth(),
                            )
                            OutputWarnFooter(presentation.warnings)
                        }
                    }
                }
            }
            if (presentation.images.isNotEmpty() || tool.truncated) {
                OutputBlockSlot(truncated = tool.truncated) {
                    Column(modifier = Modifier.fillMaxWidth()) {
                        ToolResultImages(presentation.images)
                        if (tool.truncated) {
                            Text(
                                text = stringResource(R.string.tool_output_truncated),
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(vertical = LocalAragentSpacingTokens.current.xs),
                            )
                        }
                    }
                }
            }
        })
    }
    Column(modifier = Modifier.fillMaxWidth()) {
        UnifiedBlockCard(
            // Prototype rail chrome: transparent card, no outer
            // border; the straight nested body rail is neutral,
            // red on error (error border sits on the output slot).
            borderColor = MaterialTheme.colorScheme.outlineVariant,
            bordered = false,
            containerFill = null,
            bodyRailColor = null,
            compactHeader = true,
            expanded = expanded,
            onToggle = {
                val next = !expanded
                expansionReporter?.invoke(tool.id, next)
                expanded = next
            },
            title = headerTitle,
            onLongClick = {
                haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                menuExpanded = true
            },
            headerIcon = toolIconFor(canonicalToolName),
            headerIconTint = if (failed) MaterialTheme.colorScheme.error else titleColor,
            headerSpinner = tool.running,
            titleItalic = spec.titleItalic,
            titleColor = titleColor,
            factsText = factsText,
            factsIcon = if (canonicalToolName == "grep" || canonicalToolName == "ast_grep") {
                AragentIcons.Outlined.MatchRing
            } else {
                null
            },
            factsColor = MaterialTheme.colorScheme.onSurface,
            warningBadge = presentation.warnings.badgeCount,
            trailingBadge = if (showErrorBadge) {
                { SoftErrorBadge(text = errorBadgeText) }
            } else {
                null
            },
            // Single external-open affordance lives in the header;
            // output slots below carry no floating viewer button.
            headerExternalAction = if (expanded) {
                when {
                    useMultiEdit -> ({ multiDiffPath = presentation.editFiles.firstOrNull()?.path })
                    isEditFamily -> ({ diffDialogPath = singleEditPath })
                    isWriteMulti -> ({ writeFullPath = presentation.writeFiles.firstOrNull()?.path })
                    isSingleWrite && writeContent != null -> ({ writeFullContent = writeContent })
                    isRead -> ({ showReadFull = true })
                    presentation.grepGroups.size > 1 -> ({ showGrepFull = true })
                    else -> ({ showOutputFull = true })
                }
            } else {
                null
            },
            headerExtraWeighted = isWriteCard && !(isSingleWrite && expanded),
            headerExtra = {
                val drillChildId = if (canonicalToolName == "task") tool.childSessionId() else null
                when {
                    drillChildId != null && openChildSession != null -> IconButton(
                        onClick = { openChildSession(drillChildId, tool.taskRoleLabel()) },
                    ) {
                        Icon(
                            imageVector = AragentIcons.AutoMirrored.Outlined.OpenInNew,
                            contentDescription = stringResource(R.string.drill_open_child),
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                        )
                    }
                    presentation.xdDevice != null && !isSingleWrite -> {
                        when {
                            denied -> Text(
                                text = TOOL_DENIED_STATUS_LABEL,
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                softWrap = false,
                                maxLines = 1,
                            )
                            failed -> Unit
                            overallStats.added > 0 || overallStats.removed > 0 -> DiffStatsText(
                                stats = overallStats,
                                staged = showsStagedDiffChip(presentation.isStaged, overallStats),
                            )
                            else -> Text(
                                text = "✓",
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                softWrap = false,
                                maxLines = 1,
                            )
                        }
                    }
                    isRead && readTargetLines.size == 1 -> {
                        val path = readTargetLines.single()
                        Row(
                            modifier = Modifier.weight(HEADER_PATH_WEIGHT, fill = false),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(spacing.sm),
                        ) {
                            StartTruncatingPathText(
                                path = path,
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }
                    isRead && readTargetLines.isNotEmpty() -> {
                        Row(
                            modifier = Modifier.weight(HEADER_PATH_WEIGHT, fill = false),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(spacing.sm),
                        ) {
                            StartTruncatingPathText(
                                path = readTargetLines.joinToString(", "),
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }
                    isSingleWrite -> {
                        if (!expanded) {
                            Row(
                                modifier = Modifier.weight(HEADER_PATH_WEIGHT, fill = false),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(spacing.sm),
                            ) {
                                singleWritePathRow(Modifier.weight(1f, fill = false))
                            }
                        }
                    }
                    isWriteMulti -> {
                        Row(
                            modifier = Modifier.weight(1f),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(spacing.sm),
                        ) {
                            Text(
                                text = presentation.writeFiles.size.toString(),
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                softWrap = false,
                                overflow = TextOverflow.Clip,
                                maxLines = 1,
                            )
                            if (writeLineCount > 0) {
                                AragentPill(text = lineCountLabel(writeLineCount))
                            }
                        }
                    }
                    useMultiEdit -> {
                        Text(
                            text = presentation.editFiles.size.toString(),
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            softWrap = false,
                            overflow = TextOverflow.Clip,
                            maxLines = 1,
                        )
                        if (astEditHeaderStatsVisible(
                                isAstEdit = canonicalToolName == "ast_edit",
                                editFileCount = presentation.editFiles.size,
                                expanded = expanded,
                            )
                        ) {
                            DiffStatsText(
                                stats = multiStats,
                                staged = showsStagedDiffChip(presentation.isStaged, multiStats),
                            )
                        }
                    }
                    isTodo -> {
                        val progress = todoHeaderProgress(presentation.todoCounts)
                        val blocked = presentation.todoCounts?.blocked ?: 0
                        if (progress != null) {
                            Text(
                                text = if (blocked > 0) {
                                    "$progress " + stringResource(R.string.tool_todo_blocked_count, blocked)
                                } else {
                                    progress
                                },
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                softWrap = false,
                                overflow = TextOverflow.Clip,
                                maxLines = 1,
                            )
                        }
                    }
                }
            },
            collapsedInput = collapsedInputContent,
            expandedInput = expandedInputContent,
            expandedOutput = expandedOutputContent,
        )
        if (collapsedErrorLines.isNotEmpty()) {
            InlineErrorExcerpt(
                lines = collapsedErrorLines,
                copyDescription = stringResource(R.string.tool_copy_error),
                onCopy = { copyText(errorExcerptSource) {} },
            )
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
        }
        if (multiDiffPath != null) {
            val path = multiDiffPath.orEmpty()
            val files = presentation.editFiles
            val initial = files.indexOfFirst { it.path == path }.coerceAtLeast(0)
            val tabs = files.map { file ->
                FullTextTab(
                    label = file.path.substringAfterLast('/'),
                    title = file.path.withoutWorkspaceRoot(LocalWorkspaceRoot.current),
                    lines = file.diffLines.orEmpty().map { line ->
                        val num = line.number?.let { "$it|" } ?: ""
                        when (line.kind) {
                            DiffKind.Added -> "+$num${line.text}"
                            DiffKind.Removed -> "-$num${line.text}"
                            DiffKind.Context -> " $num${line.text}"
                        }
                    },
                )
            }
            FullTextDialog(
                title = displayName,
                text = tabs.getOrNull(initial)?.lines?.joinToString("\n").orEmpty(),
                markdown = false,
                explicitTabs = tabs.takeIf { it.size > 1 },
                initialTab = initial,
            ) { multiDiffPath = null }
        }
        if (showGrepFull && presentation.grepGroups.size > 1) {
            val tabs = presentation.grepGroups.map { group ->
                FullTextTab(
                    label = group.file.substringAfterLast('/'),
                    title = group.file.withoutWorkspaceRoot(LocalWorkspaceRoot.current),
                    lines = group.matches.map { match -> "${match.lineNo}${match.marker} ${match.text}" },
                )
            }
            FullTextDialog(
                title = displayName,
                text = tabs.firstOrNull()?.lines?.joinToString("\n").orEmpty(),
                markdown = false,
                explicitTabs = tabs,
                initialTab = 0,
            ) { showGrepFull = false }
        }
        val openedFromOutput = showOutputFull && !showInputFull
        val showPairFull = (showInputFull && expandedText.isNotBlank()) ||
            (showOutputFull && outputFullText.isNotBlank())
        if (showPairFull) {
            val pair = splitVerbatimLines(expandedText) to splitVerbatimLines(outputFullText)
            FullTextDialog(
                title = if (openedFromOutput) outputTitle else inputTitle,
                text = if (openedFromOutput) outputFullText else expandedText,
                markdown = inputMarkdown && !openedFromOutput,
                pair = pair,
                initialTab = if (openedFromOutput) 1 else 0,
                stackedPair = true,
                defaultWrap = !fullViewDefaultsNoWrap(canonicalToolName),
            ) {
                showInputFull = false
                showOutputFull = false
            }
        }
        writeFullContent?.let { content ->
            FullTextDialog(title = inputTitle, text = content, markdown = false) { writeFullContent = null }
        }
        writeFullPath?.let { path ->
            val files = presentation.writeFiles
            val initial = files.indexOfFirst { it.path == path }.coerceAtLeast(0)
            val tabs = files.map { file ->
                FullTextTab(
                    label = file.path.substringAfterLast('/'),
                    title = file.path.withoutWorkspaceRoot(LocalWorkspaceRoot.current),
                    lines = splitVerbatimLines(file.content),
                )
            }
            FullTextDialog(
                title = inputTitle,
                text = files.getOrNull(initial)?.content.orEmpty(),
                markdown = false,
                explicitTabs = tabs.takeIf { it.size > 1 },
                initialTab = initial,
            ) { writeFullPath = null }
        }
        if (showReadFull) {
            val sectionCount = readSections.count { it.first != null }
            val notePathCount = NOTE_INTERPRETED_COUNT_REGEX
                .find(presentation.primaryText.trimStart())?.groupValues?.get(1)?.toIntOrNull() ?: 0
            val readFileCount = maxOf(readTargetLines.size, sectionCount, notePathCount)
            val multiRead = readFileCount > 1 ||
                presentation.primaryText.startsWith("Note: interpreted as")
            val readDialogTitle = if (multiRead) {
                pluralStringResource(
                    R.plurals.tool_read_files_count,
                    readFileCount,
                    readFileCount,
                )
            } else {
                readTargetLines.firstOrNull().orEmpty()
            }
            FullTextDialog(
                title = readDialogTitle,
                text = presentation.primaryText,
                markdown = false,
                multiFile = multiRead,
            ) { showReadFull = false }
        }
        val dialogLines = diffDialogPath?.let { path ->
            presentation.editFiles.firstOrNull { it.path == path }?.diffLines ?: presentation.diffLines
        }
        if (diffDialogPath != null && !dialogLines.isNullOrEmpty()) {
            val lines = dialogLines.orEmpty()
            val lineNumbers = remember(lines) { diffLineNumbers(lines) }
            FullScreenDialog(
                title = diffDialogPath.orEmpty().withoutWorkspaceRoot(LocalWorkspaceRoot.current),
                closeDescription = stringResource(R.string.diff_close),
                onDismiss = { diffDialogPath = null },
                subtitle = formatDiffStatsSuffix(diffStatsOf(lines)),
                headerActions = {
                    IconButton(
                        onClick = {
                            clipboard.setText(
                                AnnotatedString(
                                    lines.joinToString("\n") { line ->
                                        val sign = when (line.kind) {
                                            DiffKind.Added -> "+"
                                            DiffKind.Removed -> "-"
                                            DiffKind.Context -> " "
                                        }
                                        sign + line.text
                                    },
                                ),
                            )
                            haptic.performHapticFeedback(HapticFeedbackType.Confirm)
                            Toast.makeText(context, copiedLabel, Toast.LENGTH_SHORT).show()
                        },
                        modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Icon(
                            imageVector = AragentIcons.Outlined.ContentCopy,
                            contentDescription = stringResource(R.string.full_text_copy),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                        )
                    }
                    IconButton(
                        onClick = { diffWrap = !diffWrap },
                        modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Icon(
                            imageVector = AragentIcons.Outlined.WrapText,
                            contentDescription = stringResource(R.string.diff_wrap_toggle),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                        )
                    }
                },
            ) {
                Box(
                    modifier = Modifier.weight(1f).fillMaxWidth()
                        .verticalScroll(rememberScrollState())
                        .padding(LocalAragentSpacingTokens.current.lg),
                ) {
                    if (diffWrap) {
                        DiffLinesView(lines = lines, foldContext = false, softWrap = true, lineNumbers = lineNumbers)
                    } else {
                        Box(modifier = Modifier.horizontalScroll(rememberScrollState())) {
                            DiffLinesView(lines = lines, foldContext = false, softWrap = false, lineNumbers = lineNumbers)
                        }
                    }
                }
            }
        }
    }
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
        FullTextDialog(title = dialogTitle, text = allLines.joinToString("\n"), markdown = false) { showFull = false }
    }
}



/** Grep/AstGrep gutter width: widest `lineNo+marker` text at the
 *  measured digit width (min 2 digits); the gap before the code
 *  column is a separate 6dp spacer in the row. Pure/testable. */
internal fun grepGutterWidthDp(digitWidthDp: Dp, maxGutterChars: Int): Dp =
    digitWidthDp * maxOf(2, maxGutterChars)

/** Grep expanded body: per-file header with match count, matches under
 *  it with the literal query substring highlighted, head-capped at
 *  [TOOL_INLINE_MATCH_CAP] matches (per-file headers preserved; groups
 *  past the cap are hidden whole). A single group whose file is the
 *  searched path drops its header — the card header already shows it
 *  ([shouldHideGrepGroupHeader]). Trailer lines render after. Two
 *  columns per match (gutter + weighted code) so wrapped
 *  continuations align under the code, not the gutter. */

@Composable
private fun GrepGroupsView(
    groups: List<GrepFileGroup>,
    trailer: List<String>,
    query: String?,
    color: Color,
    searchPath: String? = null,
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
    Column(modifier = Modifier.fillMaxWidth()) {
        groups.forEachIndexed { groupIndex, group ->
            if (renderedMatches >= TOOL_INLINE_MATCH_CAP) return@forEachIndexed
            val hideHeader = shouldHideGrepGroupHeader(groups.size, group.file, searchPath)
            var groupOpen by remember(group.file, groupIndex == 0) { mutableStateOf(groupIndex == 0 || hideHeader) }
            if (!hideHeader) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(MaterialTheme.colorScheme.surfaceContainerLow)
                        .clickable { groupOpen = !groupOpen }
                        .padding(
                            horizontal = LocalAragentSpacingTokens.current.md,
                            vertical = LocalAragentSpacingTokens.current.sm,
                        ),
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
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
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
                Row(modifier = Modifier.fillMaxWidth()) {
                    Text(
                        text = gutterText,
                        style = AragentMono.label,
                        color = syntax.gutter,
                        softWrap = false,
                        textAlign = TextAlign.End,
                        modifier = Modifier.width(gutterWidth),
                    )
                    Spacer(modifier = Modifier.width(LocalAragentSpacingTokens.current.dense))
                    Text(
                        text = annotated,
                        style = AragentMono.label,
                        color = color,
                        softWrap = true,
                        modifier = Modifier.weight(1f),
                    )
                }
            }
        }
        trailer.forEach { line ->
            // ast_grep `meta:` trailer lines render muted italic; other
            // trailer lines keep the gutter tone (grep unchanged).
            val isMetaLine = isGrepMetaLine(line)
            Text(
                text = line,
                style = if (isMetaLine) {
                    AragentMono.label.copy(fontStyle = FontStyle.Italic)
                } else {
                    AragentMono.label
                },
                color = if (isMetaLine) syntax.meta else syntax.gutter,
                softWrap = true,
                modifier = Modifier.fillMaxWidth(),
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
        modifier = Modifier.fillMaxWidth().padding(horizontal = LocalAragentSpacingTokens.current.md, vertical = LocalAragentSpacingTokens.current.sm),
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

@Composable
private fun DiffLinesView(
    lines: List<DiffLine>,
    modifier: Modifier = Modifier,
    foldContext: Boolean = true,
    gapExpanded: Map<Int, Int> = emptyMap(),
    onGapExpanded: ((Int) -> Unit)? = null,
    softWrap: Boolean = true,
    lineNumbers: List<String?>? = null,
) {
    if (lines.isEmpty()) return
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
                            .padding(horizontal = spacing.sm, vertical = spacing.dense),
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
                                .then(if (softWrap) Modifier.fillMaxWidth() else Modifier)
                                .padding(horizontal = spacing.sm),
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
                                .padding(horizontal = spacing.sm, vertical = spacing.dense),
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
                        // Straight 3dp rail + light row tint on
                        // added/removed rows (token colors at low alpha
                        // over the surface; readable on AMOLED and
                        // light themes); context rows stay plain. The
                        // +/- sign still carries the kind.
                        val railColor = when (line.kind) {
                            DiffKind.Added -> stripeColors.diffAdded
                            DiffKind.Removed -> stripeColors.diffRemoved
                            DiffKind.Context -> null
                        }
                        val rowBg = when (line.kind) {
                            DiffKind.Added -> stripeColors.diffAdded.copy(alpha = 0.11f)
                            DiffKind.Removed -> stripeColors.diffRemoved.copy(alpha = 0.12f)
                            DiffKind.Context -> Color.Transparent
                        }
                        Row(
                            modifier = Modifier
                                .then(if (softWrap) Modifier.fillMaxWidth() else Modifier)
                                .background(rowBg)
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
                                )
                                .padding(horizontal = spacing.sm),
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
                                    textAlign = TextAlign.End,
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
                                    text = line.text.ifEmpty { " " },
                                    style = AragentMono.label,
                                    color = semanticColor,
                                    softWrap = true,
                                    modifier = Modifier.weight(1f),
                                )
                            } else {
                                Text(
                                    text = line.text.ifEmpty { " " },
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
 *  args under a label with copy action. Both forms sit on a tonal
 *  [Surface] in ONE output container (never an Input+Output label
 *  pair for the same payload), so the body wraps, scrolls within
 *  [LocalBlockMaxHeight], and offers the shared full-view viewer. */
@Composable
fun ApprovalArgsPreview(
    toolName: String,
    args: String,
    label: String,
    copyDescription: String,
    modifier: Modifier = Modifier,
) {
    val factsLabels = rememberDetailsFactsLabels()
    val lines = remember(toolName, args, factsLabels) {
        buildToolPresentation(
            ToolRun(id = "", name = toolName, args = args, running = false),
            factsLabels = factsLabels,
        ).diffLines
    }
    var showFull by remember { mutableStateOf(false) }
    val clipboard = LocalClipboardManager.current
    val haptic = LocalHapticFeedback.current
    val copiedLabel = stringResource(R.string.tool_copied)
    val approvalContext = LocalContext.current
    val viewerDescription = stringResource(R.string.tool_open_full_view)
    val fullTitle = stringResource(R.string.tool_full_view_title, toolName, label)
    // Write payloads are code, never markdown (mono gate, see
    // [payloadUsesMarkdown]).
    val markdown = payloadUsesMarkdown(
        canonicalToolName = toolIdentity(toolName).canonicalName,
        spec = ToolRendererRegistry.specFor(toolName),
        expandedText = args,
        argsText = args,
    )
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.surfaceContainerLow,
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
        if (!lines.isNullOrEmpty()) {
            OutputBlockSlot(
                viewerContentDescription = viewerDescription,
                onViewerClick = { showFull = true },
                nestedScrollGate = false,
            ) {
                DiffLinesView(lines = lines.orEmpty())
            }
        } else {
            OutputBlockSlot(
                viewerContentDescription = viewerDescription,
                onViewerClick = { showFull = true },
                nestedScrollGate = false,
            ) {
                Column(modifier = Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = label,
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurface,
                            modifier = Modifier.weight(1f),
                        )
                        if (args.isNotEmpty()) {
                            AragentCopyButton(
                                text = args,
                                contentDescription = copyDescription,
                            )
                        }
                    }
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
    }
    if (showFull && (!lines.isNullOrEmpty() || args.isNotEmpty())) {
        if (!lines.isNullOrEmpty()) {
            FullScreenDialog(
                title = fullTitle,
                closeDescription = stringResource(R.string.diff_close),
                onDismiss = { showFull = false },
                headerActions = {
                    IconButton(
                        onClick = {
                            clipboard.setText(
                                AnnotatedString(
                                    lines.orEmpty().joinToString("\n") { line ->
                                        val sign = when (line.kind) {
                                            DiffKind.Added -> "+"
                                            DiffKind.Removed -> "-"
                                            DiffKind.Context -> " "
                                        }
                                        sign + line.text
                                    },
                                ),
                            )
                            haptic.performHapticFeedback(HapticFeedbackType.Confirm)
                            Toast.makeText(approvalContext, copiedLabel, Toast.LENGTH_SHORT).show()
                        },
                        modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Icon(
                            imageVector = AragentIcons.Outlined.ContentCopy,
                            contentDescription = stringResource(R.string.full_text_copy),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                        )
                    }
                },
            ) {
                Box(
                    modifier = Modifier.weight(1f).fillMaxWidth()
                        .verticalScroll(rememberScrollState())
                        .padding(LocalAragentSpacingTokens.current.lg),
                ) {
                    DiffLinesView(lines = lines.orEmpty(), foldContext = false)
                }
            }
        } else {
            FullTextDialog(
                title = fullTitle,
                text = args,
                markdown = markdown,
                defaultWrap = !fullViewDefaultsNoWrap(toolName),
            ) { showFull = false }
        }
    }
}


@Suppress("CyclomaticComplexMethod")
internal fun toolIconFor(name: String): ImageVector =
    when {
        name.equals("git", ignoreCase = true) -> AragentIcons.Outlined.GitBranch
        else -> when (ToolRendererRegistry.specFor(name).iconKind) {
            ToolIconKind.Edit -> AragentIcons.Outlined.EditNote
            ToolIconKind.Todo -> AragentIcons.Outlined.TodoChecklist
            ToolIconKind.Search -> Icons.Outlined.Search
            ToolIconKind.FileText -> AragentIcons.Outlined.FileText
            ToolIconKind.TerminalPrompt -> AragentIcons.Outlined.TerminalPrompt
            ToolIconKind.CodeBrackets -> AragentIcons.Outlined.CodeBrackets
            ToolIconKind.Psychology -> AragentIcons.Outlined.Psychology
            ToolIconKind.FolderStroke -> AragentIcons.Outlined.FolderStroke
            ToolIconKind.FindLetter -> AragentIcons.Outlined.FindLetter
            ToolIconKind.GlobeDownload -> AragentIcons.Outlined.GlobeDownload
            ToolIconKind.DoublePencil -> AragentIcons.Outlined.DoublePencil
            ToolIconKind.LetterPencil -> AragentIcons.Outlined.LetterPencil
            ToolIconKind.WrenchQuestion -> AragentIcons.Outlined.WrenchQuestion
            ToolIconKind.Pencil -> AragentIcons.Outlined.Pencil
            ToolIconKind.Globe -> AragentIcons.Outlined.Language
            ToolIconKind.Help -> AragentIcons.Outlined.HelpOutline
        }
    }
