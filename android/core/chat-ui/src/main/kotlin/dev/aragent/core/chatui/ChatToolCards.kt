package dev.aragent.core.chatui

import android.graphics.BitmapFactory
import android.util.Base64
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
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
import androidx.compose.material.icons.outlined.Build
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.Icon
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.material3.IconButton
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.HorizontalDivider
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
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.unit.Velocity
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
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
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.Dp
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.BlockRole
import dev.aragent.core.ui.BlockSlot
import dev.aragent.core.ui.BlockStack
import dev.aragent.core.ui.LocalBlockMaxHeight
import dev.aragent.core.ui.verticalStripeRail
import dev.aragent.core.ui.ScrollableBlockBody
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.AragentMono
import dev.aragent.core.ui.tnum
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentCopyButton
import dev.aragent.core.ui.rememberClipboardCopy
import dev.aragent.core.ui.FullScreenDialog
import dev.aragent.core.ui.formatDuration
import dev.aragent.core.ui.AragentMenuItem
import dev.aragent.core.ui.AragentPill
import dev.aragent.core.ui.MarkdownText
import dev.aragent.core.ui.LocalToolSyntaxColors
import dev.aragent.core.ui.ToolSyntaxColors
import androidx.compose.foundation.layout.BoxWithConstraints
import dev.aragent.core.ui.LocalAragentStripeColors
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Constraints
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.flow.first
import kotlin.math.roundToInt


/**
 * Elapsed label for a finished, non-error tool, in the shared OMP
 * `formatDuration` scale (Formatters.kt; OMP packages/utils/src/format.ts:10-27)
 * also used by the turn footer. Null while running/failed, when either
 * instant is missing/non-positive, or when the elapsed time is zero
 * or negative. Sub-second positive elapsed renders as `Nms`.
 */
internal fun toolElapsedLabel(tool: ToolRun): String? =
    if (tool.running || tool.isError) null else toolPillLabel(tool, nowMs = 0L)

/** Header title style for a tool card: the `think` tool renders italic
 *  (mirroring the inline thinking block); every other tool keeps [base]. */
internal fun toolTitleStyle(base: TextStyle, toolName: String): TextStyle =
    if (ToolRendererRegistry.specFor(toolName).titleItalic) {
        base.copy(fontStyle = FontStyle.Italic)
    } else {
        base
    }

/** Start instant for elapsed arithmetic: [ToolRun.startedAt] when known,
 *  else the creation stamp every pill path falls back to. */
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
 *  for a finished tool with both instants, its elapsed span — including
 *  failed tools (the pill reports time, not status). Null when no
 *  elapsed is known or it is zero/negative. */
internal fun toolPillLabel(tool: ToolRun, nowMs: Long): String? {
    if (tool.running) return runningElapsedLabel(tool, nowMs)
    val start = tool.toolStartMs() ?: return null
    val finish = tool.finishedAt ?: tool.createdAt ?: return null
    val elapsedMs = finish - start
    // Zero/negative elapsed (interrupted fallback start==finish, or
    // instant tools) renders NO pill — a bogus `0ms` chip per replayed
    // row is worse than none (pass-2 audit). Backend `duration_ms`
    // replaces this arithmetic entirely.
    if (elapsedMs <= 0L) return null
    return formatDuration(elapsedMs)
}

/** Zero-width-space break opportunities after path/command
 *  separators (user QA: header wraps at natural points instead of
 *  horizontal scroll). Break AFTER: `/` (not `//` scheme), `\`, `_`,
 *  `-` (not digit-digit), `=`, `$`, `"`, `'`, backtick, `(`, `|`,
 *  `+`, `<`; `.`/`:` only BETWEEN LETTERS (never inside numbers like
 *  `3.5`/`1,000`); `&`/`;`/`>` shell chains; closing brackets/quotes;
 *  and long letter/digit runs (>18 chars without spaces). ZWSP is
 *  invisible — pure break hints. */
internal fun insertHeaderBreaks(text: String): String {
    if (text.length < 8) return text
    val out = StringBuilder(text.length + text.length / 8)
    var runStart = 0
    for (index in text.indices) {
        val ch = text[index]
        out.append(ch)
        val prev = text.getOrNull(index - 1)
        val next = text.getOrNull(index + 1)
        val breakAfter = when (ch) {
            '/' -> next != '/' && next != null
            '\\', '_', '=', '$', '"', '\'', '`', '(', '|', '+', '<', ')', ']', '}' ->
                next != null && !next.isWhitespace()
            ',', '.', ':' -> next != null && next.isLetter() && prev?.isLetter() == true
            '-' -> next != null && !next.isWhitespace() && !(prev?.isDigit() == true && next.isDigit())
            '&', ';', '>' -> true
            else -> false
        }
        val longRun = index - runStart >= 18 && ch.isLetterOrDigit()
        if (breakAfter || longRun) {
            out.append('\u200B')
            runStart = index + 1
        }
        if (ch.isWhitespace()) runStart = index + 1
    }
    return out.toString()
}

/** Aggregate duration for a group/digest pill: wall-clock span
 *  (max end − min start) when any started/finished timestamps exist —
 *  running tools end at [nowMs] when supplied; otherwise the sum of
 *  finished per-tool elapsed spans. Null when nothing is countable. */
internal fun aggregateDurationMs(tools: List<ToolRun>, nowMs: Long? = null): Long? {
    var minStart: Long? = null
    var maxEnd: Long? = null
    var sumMs = 0L
    var hasFinishedPair = false
    for (tool in tools) {
        val start = tool.toolStartMs()
        // Settled tools without finished_at (interrupted fold gap on
        // replay): end falls back to createdAt like the per-tool pill
        // so digest aggregates don't vanish. Zero-length spans
        // (createdAt == finishedAt orphan rows) must NOT inflate the
        // wall-clock span: only strictly positive spans move min/max.
        val end = when {
            tool.finishedAt != null -> tool.finishedAt
            tool.running -> nowMs
            else -> tool.createdAt
        }
        if (start != null && end != null && end > start) {
            minStart = minStart?.let { minOf(it, start) } ?: start
            maxEnd = maxEnd?.let { maxOf(it, end) } ?: end
            if (!tool.running) {
                hasFinishedPair = true
                sumMs += end - start
            }
        }
    }
    val spanMs = minStart?.let { start -> maxEnd?.let { end -> (end - start).takeIf { it > 0L } } }
    if (spanMs != null) return spanMs
    return sumMs.takeIf { hasFinishedPair && it > 0L }
}

/** Aggregate pill label ([aggregateDurationMs] formatted); null when
 *  no aggregate duration is known. */
internal fun aggregatePillLabel(tools: List<ToolRun>, nowMs: Long? = null): String? =
    aggregateDurationMs(tools, nowMs)?.let { formatDuration(it) }

/** Whether the realtime pill ticker should run for a group/digest. */
internal fun aggregateElapsedTickEnabled(tools: List<ToolRun>): Boolean =
    tools.any { runningElapsedTickEnabled(it) }


/** Time pill shown inside a card/digest header row: delegated to
 *  [AragentPill] with its frozen metrics (surfaceContainerHighest fill,
 *  8dp×2dp padding, labelSmall tabular-nums). Rendered at the header
 *  row's far right so it never straddles or overflows the card
 *  contour. The header expander stacks directly below it (user QA). */
@Composable
internal fun TimePill(
    label: String,
    modifier: Modifier = Modifier,
) {
    AragentPill(
        text = label,
        modifier = modifier,
        container = MaterialTheme.colorScheme.surfaceContainerHighest,
        contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
        trailing = null,
        textStyle = MaterialTheme.typography.labelSmall.tnum,
        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
    )
}

/** Execution state of a tool (accent/pill styling; no icon indicator).
 *  No pending flag exists on [ToolRun], so [Pending] is the aggregate
 *  fallback (empty/mixed groups); every error — benign skips
 *  included — is [Failed] for presentation. */
internal enum class ToolStatusKind { Running, Succeeded, Failed, Pending }

internal fun toolStatusKind(tool: ToolRun, detailsFailed: Boolean = toolDetailsFailed(tool)): ToolStatusKind = when {
    tool.running -> ToolStatusKind.Running
    tool.isError || detailsFailed -> ToolStatusKind.Failed
    else -> ToolStatusKind.Succeeded
}

/** Aggregate for grouped cards and the turn digest: running wins, then
 *  any failure, then all-done; anything else (empty or a mix without
 *  a winner) stays neutral (pending). */
internal fun aggregateToolStatusKind(tools: List<ToolRun>): ToolStatusKind = when {
    tools.any { it.running } -> ToolStatusKind.Running
    tools.any { toolStatusKind(it) == ToolStatusKind.Failed } -> ToolStatusKind.Failed
    tools.isNotEmpty() && tools.all { toolStatusKind(it) == ToolStatusKind.Succeeded } ->
        ToolStatusKind.Succeeded
    else -> ToolStatusKind.Pending
}

/** Grouped child label dimming: pending children render dimmed
 *  (onSurfaceVariant); running/succeeded children render normal
 *  onSurface text, failed children keep error styling. */
internal fun groupedChildLabelDimmed(kind: ToolStatusKind): Boolean =
    kind == ToolStatusKind.Pending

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

/** Wall-clock now for running pills: the host ticker when provided
 *  (> 0), otherwise a local 1s fallback loop so hosts without
 *  [LocalTickerMs] (legacy chat) still tick instead of freezing at
 *  the initial label. Reads happen inside [derivedStateOf]; the
 *  fallback loop runs only while no host ticker is provided. */
@Composable
internal fun rememberTickerNowMsState(): State<Long> {
    val ticker = LocalTickerMs.current
    var fallbackNow by remember { mutableStateOf(System.currentTimeMillis()) }
    val hostProvided by remember(ticker) { derivedStateOf { ticker.value > 0L } }
    LaunchedEffect(hostProvided) {
        if (!hostProvided) {
            while (true) {
                fallbackNow = System.currentTimeMillis()
                delay(1_000)
            }
        }
    }
    return remember(ticker) {
        derivedStateOf {
            val t = ticker.value
            if (t > 0L) t else fallbackNow
        }
    }
}


/** Label of a grouped child row: its collapsed input when present; a todo
 *  (blank collapsed input by design) falls back to its facts (`op`,
 *  progress) joined ` | ` so grouped todo calls stay distinguishable;
 *  anything else falls back to the header verb. */
internal fun groupedChildLabel(toolName: String, presentation: ToolPresentation): String {
    if (presentation.collapsedInput.isNotBlank()) return presentation.collapsedInput
    if (ToolRendererRegistry.specFor(toolName).bodyKind == ToolBodyKind.Todo) {
        val facts = presentation.factsLines.filter { it.isNotBlank() }
        if (facts.isNotEmpty()) return facts.joinToString(" | ")
    }
    return presentation.header
}


/** Pure threshold gate for nested scrolling inside a capped preview (the
 *  expanded thinking card): the drag distance actually scrolled inside
 *  accumulates (signed px) and the leftover delta is absorbed while the
 *  accumulated distance stays below [thresholdPx]; beyond it the leftover
 *  passes to the outer timeline. A direction change restarts the
 *  accumulation, and [reset] (wired to both fling boundaries) zeroes it.
 *  Fling-driven (`SideEffect`) deltas never feed the gate. */
internal class ThresholdScrollGate(private val thresholdPx: Float) {
    var accumulatedPx: Float = 0f
        private set

    /** Feeds one post-scroll delta; returns how much of [availableY] the
     *  gate absorbs (the full leftover below the threshold, zero above). */
    fun onPostScrollY(consumedY: Float, availableY: Float): Float {
        val delta = consumedY + availableY
        accumulatedPx = when {
            delta == 0f -> accumulatedPx
            accumulatedPx == 0f || (delta > 0f) == (accumulatedPx > 0f) -> accumulatedPx + delta
            else -> delta
        }
        return if (kotlin.math.abs(accumulatedPx) < thresholdPx) availableY else 0f
    }

    fun reset() {
        accumulatedPx = 0f
    }
}

internal fun thresholdScrollConnectionFor(gate: ThresholdScrollGate) =
    object : NestedScrollConnection {
        override fun onPostScroll(
            consumed: Offset,
            available: Offset,
            source: NestedScrollSource,
        ): Offset = if (source == NestedScrollSource.UserInput) {
            Offset(0f, gate.onPostScrollY(consumed.y, available.y))
        } else {
            // Fling-driven deltas (SideEffect) never feed the gate:
            // they would leave it stuck open for the next drag.
            Offset.Zero
        }

        override suspend fun onPreFling(available: Velocity): Velocity {
            gate.reset()
            return Velocity.Zero
        }

        override suspend fun onPostFling(consumed: Velocity, available: Velocity): Velocity {
            gate.reset()
            return Velocity.Zero
        }
    }

@Composable
internal fun rememberThresholdScrollConnection(gate: ThresholdScrollGate) =
    remember(gate) { thresholdScrollConnectionFor(gate) }

/** Expansion state of a grouped tool card: parent open flag plus the set
 *  of open child ids. Invariant: a closed parent has no open children. */
internal data class GroupExpansion(
    val parentOpen: Boolean = false,
    val openChildren: Set<String> = emptySet(),
)

/** Tap on the parent card: with any child open it closes everything
 *  (parent + children cleared); otherwise it toggles the parent. */
internal fun groupExpansionOnParentTap(state: GroupExpansion): GroupExpansion =
    if (state.openChildren.isNotEmpty()) {
        GroupExpansion(parentOpen = false, openChildren = emptySet())
    } else {
        state.copy(parentOpen = !state.parentOpen)
    }

/** Tap on a child row: a closed parent only opens (child untouched);
 *  with the parent open it toggles just that child. */
internal fun groupExpansionOnChildTap(state: GroupExpansion, childId: String): GroupExpansion =
    if (!state.parentOpen) {
        state.copy(parentOpen = true)
    } else if (childId in state.openChildren) {
        state.copy(openChildren = state.openChildren - childId)
    } else {
        state.copy(openChildren = state.openChildren + childId)
    }

internal fun groupExpansionSaver() = listSaver<GroupExpansion, Any>(
    save = { listOf<Any>(it.parentOpen, it.openChildren.toList()) },
    restore = { saved ->
        @Suppress("UNCHECKED_CAST")
        GroupExpansion(
            parentOpen = saved[0] as Boolean,
            openChildren = (saved[1] as List<String>).toSet(),
        )
    },
)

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

/** ast_grep `meta:` trailer lines keep their two-space indent in
 *  the trailer; match after leading spaces so they render muted. */
internal fun isGrepMetaLine(line: String): Boolean =
    line.trimStart().startsWith("meta:")

/** Standalone fold ellipsis row (`DiffLine("…", Context, null)` from
 *  ast_edit section diffs): renders aligned at the code column like
 *  hunk/fold rows, and carries no line number. */
internal fun isDiffEllipsisRow(line: DiffLine): Boolean =
    line.kind == DiffKind.Context && line.number == null && line.text == "…"

/** Two-stroke angle glyph: two adjacent sides, no third side; apex down
 *  when collapsed, up when expanded (user rule, 2026-12-24). */
@Composable
fun ChevronGlyph(expanded: Boolean, modifier: Modifier = Modifier) {
    val color = MaterialTheme.colorScheme.onSurfaceVariant
    Canvas(modifier = modifier.size(LocalAragentDimensTokens.current.iconSm)) {
        val stroke = 1.5.dp.toPx()
        val apexY = if (expanded) size.height * 0.35f else size.height * 0.65f
        val armY = if (expanded) size.height * 0.7f else size.height * 0.3f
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


internal enum class TruncatedFooterKind { Lines, Matches }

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

/** External full-screen view of complete untruncated content. */
@Composable
private fun FullTextDialog(title: String, text: String, markdown: Boolean, onDismiss: () -> Unit) {
    FullScreenDialog(
        title = title,
        closeDescription = stringResource(R.string.tool_close_full_view),
        onDismiss = onDismiss,
    ) {
        Box(
            modifier = Modifier.weight(1f).fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(LocalAragentSpacingTokens.current.lg),
        ) {
            if (markdown) {
                MarkdownText(text = text, modifier = Modifier.fillMaxWidth())
            } else {
                SelectionContainer {
                    Text(
                        text = text.ifEmpty { " " },
                        style = AragentMono.body,
                        color = MaterialTheme.colorScheme.onSurface,
                        softWrap = true,
                    )
                }
            }
        }
    }
}

/** True inside the flat expanded body of a [UnifiedBlockCard]: output
 *  slots render transparent (no `surfaceContainerHigh` fill over the
 *  nested body rail) unless a caller passes an explicit fill. */
internal val LocalBlockFlatBody = staticCompositionLocalOf { false }

/**
 * Shared block-card template for tool cards and the thinking block.
 * One header row (icon + bold title, no colon, + [headerExtra] + fixed
 * facts + the collapsed one-line preview in a weighted box + 48dp
 * chevron; header tap toggles) with the expanded input directly below
 * it — same Meta slot, no divider — and [expandedOutput] below that.
 * Standalone mode keeps the connected [BlockStack] card; flat mode
 * ([flat], the in-actions-list and standalone-tool model) drops the
 * outer rounded card entirely: a plain column whose expanded body is
 * wrapped in a straight nested left rail ([bodyRailColor], 2dp) with
 * ~11dp start padding and no clip. Per-tool differences are the slot
 * lambdas and header params only — no per-tool layouts.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun UnifiedBlockCard(
    borderColor: Color,
    expanded: Boolean,
    onToggle: () -> Unit,
    title: String,
    modifier: Modifier = Modifier,
    bordered: Boolean = true,
    containerFill: Color? = null,
    flat: Boolean = false,
    bodyRailColor: Color? = null,
    compactHeader: Boolean = false,
    onLongClick: (() -> Unit)? = null,
    headerIcon: ImageVector? = null,
    headerIconTint: Color = Color.Unspecified,
    titleItalic: Boolean = false,
    titleColor: Color = Color.Unspecified,
    headerExtra: @Composable () -> Unit = {},
    factsText: String? = null,
    factsColor: Color? = null,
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
    // Expanded input folds (with LazyList scroll compensation via
    // FoldVisibility) when it differs from the collapsed preview;
    // identical collapsed/expanded rows (edit path row) stay put.
    val foldInput = expandedInput != null && expandedInput !== collapsedInput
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
            if (headerIcon != null) {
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
                    fontWeight = FontWeight.SemiBold,
                    fontStyle = if (titleItalic) FontStyle.Italic else FontStyle.Normal,
                    color = resolvedTitleColor,
                ),
                softWrap = false,
                overflow = TextOverflow.Clip,
                maxLines = 1,
            )
            headerExtra()
            if (!factsText.isNullOrBlank()) {
                Text(
                    text = factsText,
                    style = MaterialTheme.typography.labelMedium,
                    color = factsColor ?: MaterialTheme.colorScheme.onSurfaceVariant,
                    softWrap = false,
                    overflow = TextOverflow.Clip,
                    maxLines = 1,
                )
            }
            if (!expanded && collapsedInput != null) {
                Box(modifier = Modifier.weight(1f)) {
                    collapsedInput.invoke()
                }
            } else {
                Spacer(modifier = Modifier.weight(1f))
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
    // Expanded input directly below the header. Distinct inputs fold;
    // an identical collapsed/expanded row (edit path) renders in place
    // of the header preview while expanded.
    val expandedInputBelowHeader: @Composable () -> Unit = {
        Column {
            if (foldInput) {
                FoldVisibility(visible = expanded) {
                    Box(modifier = Modifier.padding(top = spacing.xs)) {
                        expandedInput?.invoke()
                    }
                }
            } else if (expanded) {
                Box(modifier = Modifier.padding(top = spacing.xs)) {
                    (expandedInput ?: collapsedInput)?.invoke()
                }
            }
        }
    }
    if (flat) {
        Column(
            modifier = modifier
                .fillMaxWidth()
                .then(if (containerFill != null) Modifier.background(containerFill) else Modifier)
                .then(if (bordered) Modifier.border(1.dp, borderColor) else Modifier),
        ) {
            Box(
                modifier = Modifier.padding(
                    horizontal = spacing.sm,
                    vertical = if (compactHeader) 0.dp else spacing.xs,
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
                                        )
                                    } else {
                                        Modifier
                                    },
                                )
                                .padding(
                                    start = if (bodyRailColor != null) 11.dp else spacing.sm,
                                    end = spacing.sm,
                                    bottom = if (bodyRailColor != null) spacing.sm else 0.dp,
                                ),
                        ) {
                            Column {
                                if (foldInput) {
                                    expandedInput?.invoke()
                                } else {
                                    (expandedInput ?: collapsedInput)?.invoke()
                                }
                                expandedOutput?.invoke()
                            }
                        }
                    }
                }
            }
        }
    } else {
        BlockStack(
            modifier = modifier.fillMaxWidth(),
            bordered = bordered,
            containerFill = containerFill,
            borderColor = borderColor,
        ) {
            BlockSlot(
                role = BlockRole.Meta,
                modifier = Modifier.fillMaxWidth(),
                contentPadding = PaddingValues(
                    horizontal = spacing.sm,
                    vertical = if (compactHeader) 0.dp else spacing.xs,
                ),
                leadingRailColor = bodyRailColor,
            ) {
                headerRow()
                if (foldInput || (expanded && collapsedInput != null)) {
                    expandedInputBelowHeader()
                }
            }
            // Expanded output folds as one region (header/input stay
            // stable above it); scroll compensation comes from
            // FoldVisibility exactly as the pre-unification preview did.
            if (expandedOutput != null) {
                FoldVisibility(visible = expanded) {
                    Column {
                        expandedOutput.invoke()
                    }
                }
            }
        }
    }
}

/** Collapsed one-line preview: exactly one line, ellipsized at the
 *  edge (never a glyph cut mid-character). Used for every header-row
 *  preview (tool input, think, thinking). */
@Composable
internal fun OneLinePreviewText(
    text: String,
    color: Color,
    modifier: Modifier = Modifier,
    style: TextStyle = AragentMono.label,
) {
    Text(
        text = text,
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

/** One Output slot: [BlockSlot] (Output) + [ScrollableBlockBody]
 *  around arbitrary expanded content (diff, grep groups, todo list,
 *  ask answers, …). Inside a flat body ([LocalBlockFlatBody]) the slot
 *  paints transparent unless an explicit [containerFill] is passed, so
 *  no rounded/gray output box covers the nested body rail. The viewer
 *  button draws top-end only when the content overflows. */
@Composable
internal fun OutputBlockSlot(
    modifier: Modifier = Modifier,
    followTail: Boolean = false,
    initialScrollToBottom: Boolean = false,
    nestedScrollGate: Boolean = true,
    containerFill: Color? = null,
    leadingRailColor: Color? = null,
    viewerContentDescription: String? = null,
    onViewerClick: (() -> Unit)? = null,
    truncated: Boolean = false,
    content: @Composable () -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    val flatBody = LocalBlockFlatBody.current
    BlockSlot(
        role = BlockRole.Output,
        modifier = modifier.fillMaxWidth(),
        contentPadding = PaddingValues(horizontal = spacing.sm, vertical = spacing.xs),
        containerFill = containerFill ?: if (flatBody) Color.Transparent else null,
        leadingRailColor = leadingRailColor,
    ) {
        ScrollableBlockBody(
            modifier = Modifier.fillMaxWidth(),
            expanded = true,
            maxHeight = LocalBlockMaxHeight.current,
            initialScrollToBottom = initialScrollToBottom,
            followTail = followTail,
            nestedScrollGate = nestedScrollGate,
            truncated = truncated,
            viewerContentDescription = viewerContentDescription,
            onViewerClick = onViewerClick,
        ) {
            content()
        }
    }
}

/** Colored ASCII diff stats text (`+A/-R`); renders nothing at zero. */
@Composable
internal fun DiffStatsText(stats: DiffStats, modifier: Modifier = Modifier) {
    if (stats.added <= 0 && stats.removed <= 0) return
    val syntax = LocalToolSyntaxColors.current
    Text(
        text = buildAnnotatedString {
            appendDiffStats(
                stats = stats,
                addedColor = syntax.success,
                removedColor = syntax.error,
                dimColor = syntax.dim,
            )
        },
        style = MaterialTheme.typography.labelMedium,
        softWrap = false,
        overflow = TextOverflow.Clip,
        maxLines = 1,
        modifier = modifier,
    )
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
                // overflow. Binary-search the first start index whose
                // `…`+tail fits, then format through the pure helper.
                fun fits(candidate: String): Boolean =
                    measurer.measure(
                        text = AnnotatedString(candidate),
                        style = style,
                        overflow = TextOverflow.Clip,
                        softWrap = false,
                        maxLines = 1,
                        constraints = Constraints(),
                    ).size.width <= maxWidthPx
                if (fits(path)) {
                    path
                } else {
                    var low = 1
                    var high = path.length
                    var best = path.length
                    while (low <= high) {
                        val mid = (low + high) / 2
                        if (fits("…" + path.substring(mid))) {
                            best = mid
                            high = mid - 1
                        } else {
                            low = mid + 1
                        }
                    }
                    if (best < path.length) "…" + path.substring(best) else "…"
                }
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

/** Edit path row (single + per-file): start-truncated path, diff
 *  stats attached at the right inside the same container, and a
 *  48dp diff expand button (chevron). The path text itself never
 *  expands. */
@Composable
internal fun EditPathRow(
    path: String,
    stats: DiffStats,
    expanded: Boolean,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
    showToggle: Boolean = true,
) {
    Row(
        modifier = modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
    ) {
        StartTruncatingPathText(path = path, modifier = Modifier.weight(1f))
        DiffStatsText(stats = stats)
        if (showToggle) {
            val toggleDescription = stringResource(
                if (expanded) R.string.tool_collapse_details else R.string.tool_expand_details,
            )
            IconButton(
                onClick = onToggle,
                modifier = Modifier
                    .size(LocalAragentDimensTokens.current.touchTarget)
                    .semantics { contentDescription = toggleDescription },
            ) {
                ChevronGlyph(expanded = expanded)
            }
        }
    }
}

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
    var expanded by rememberSaveable(tool.id) { mutableStateOf(tool.id in forcedExpandedToolIds) }
    var menuExpanded by rememberSaveable(tool.id) { mutableStateOf(false) }
    var showInputFull by rememberSaveable(tool.id + "-in") { mutableStateOf(false) }
    var showOutputFull by rememberSaveable(tool.id + "-out") { mutableStateOf(false) }
    var showAskAnswersFull by rememberSaveable(tool.id + "-ask") { mutableStateOf(false) }
    var showReadFull by rememberSaveable(tool.id + "-read") { mutableStateOf(false) }
    var diffDialogPath by rememberSaveable(tool.id + "-diffpath") { mutableStateOf<String?>(null) }
    var diffWrap by rememberSaveable(tool.id + "-diffwrap") { mutableStateOf(true) }
    var collapsedEditFiles by rememberSaveable(
        stateSaver = listSaver<Set<String>, String>(save = { it.toList() }, restore = { it.toSet() }),
        key = tool.id + "-files-collapsed",
    ) { mutableStateOf(emptySet()) }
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
    val presentation = remember(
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
        providedPresentation ?: buildToolPresentation(
            tool,
            readFilesLabel = { count -> resources.getQuantityString(R.plurals.tool_read_files_count, count, count) },
            grepMatchesLabel = { count -> resources.getQuantityString(R.plurals.tool_grep_matches_count, count, count) },
            grepSkippedLabel = { count -> resources.getQuantityString(R.plurals.tool_grep_skipped_count, count, count) },
            customAnswerLabel = { text -> "$customAnswerPrefix $text" },
            factsLabels = factsLabels,
        )
    }
    val failed = tool.isError || presentation.detailsFailed
    val statusKind = toolStatusKind(tool, presentation.detailsFailed)
    val canonicalToolName = presentation.canonicalToolName.ifBlank { tool.name.lowercase() }
    // Report this card's expansion to an enclosing digest so a
    // 1 -> 2+ transition keeps the digest (and this card, via
    // LocalForcedExpandedToolIds) open. No-op outside a digest.
    val expansionReporter = LocalToolExpansionReporter.current
    LaunchedEffect(tool.id, expanded) { expansionReporter?.invoke(tool.id, expanded) }
    val syntax = LocalToolSyntaxColors.current
    val stripeColors = LocalAragentStripeColors.current
    val copyText = rememberClipboardCopy()
    val spec = ToolRendererRegistry.specFor(canonicalToolName)
    val displayName = toolDisplayName(canonicalToolName)
    val isRead = spec.bodyKind == ToolBodyKind.Read
    val isTodo = spec.bodyKind == ToolBodyKind.Todo
    val isAsk = spec.bodyKind == ToolBodyKind.Ask
    val isEditFamily = spec.bodyKind == ToolBodyKind.DiffEdit || spec.bodyKind == ToolBodyKind.AstEdit
    val useMultiEdit = presentation.editFiles.size > 1 ||
        (spec.bodyKind == ToolBodyKind.AstEdit && presentation.editFiles.isNotEmpty())
    val overallStats = diffStatsOf(presentation.diffLines)
    val multiStats = if (useMultiEdit) {
        val summed = presentation.editFiles.fold(DiffStats(0, 0)) { acc, file ->
            DiffStats(acc.added + file.stats.added, acc.removed + file.stats.removed)
        }
        if (summed.added <= 0 && summed.removed <= 0) overallStats else summed
    } else {
        overallStats
    }
    val singleEditPath = presentation.collapsedInput.ifBlank {
        presentation.targetLine.substringBefore("; ").substringBefore(" (+").trim()
    }
    val collapsedText = collapsedContainerText(canonicalToolName, presentation)
    val expandedText = expandedInputText(canonicalToolName, presentation)
    val hasGenericInput = !isRead && !isTodo && !isEditFamily
    // Eval code renders verbatim mono (never the proportional markdown
    // path, matching bash/output); think renders plain italic text.
    val inputMarkdown = spec.payloadMarkdown &&
        spec.commandMode != ToolCommandMode.Eval &&
        !spec.titleItalic &&
        presentation.argsText.isNotBlank() &&
        expandedText == presentation.argsText
    val containerColor = if (statusKind == ToolStatusKind.Pending) {
        MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60)
    } else {
        syntax.value
    }
    val titleColor = when {
        statusKind == ToolStatusKind.Pending ->
            MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60)
        failed -> MaterialTheme.colorScheme.error
        else -> syntax.title
    }
    val headerTitle = if (isEditFamily) {
        "Edit"
    } else {
        presentation.headerName.removeSuffix(":").ifBlank { displayName }
    }
    // Compact header meta restored from the pre-unification header:
    // Meta tokens (glob count, grep matches/skipped labels) plus any
    // Value token the collapsed container does not already show
    // (search-tool paths, per spec.showHeaderValueTokens), plus the
    // shell `cd <dir> &&` prefix from commandCwd (shell tools only).
    // Meta folds INTO the fixed facts text (same single-line clipped
    // slot after the title): counters stay fixed-width in the header
    // row while the weighted collapsed preview absorbs the remaining
    // width and ellipsizes at the slot edge.
    val headerMetaText = if (isRead || isTodo || isEditFamily) {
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
                    if (spec.showHeaderValueTokens &&
                        token.text.isNotBlank() && token.text !in collapsedText
                    ) {
                        parts += token.text
                    }
                }
            }
        }
        parts.joinToString(" ").takeIf { it.isNotBlank() }
    }
    // Read/edit-family headers suppress generic facts (file count /
    // `N modified` + diff stats live in headerExtra); their compact
    // details facts (notes count, failed/applied, parse errors, …)
    // still surface here. Todo progress stays headerExtra-only.
    val factsText = when {
        isTodo -> null
        isRead || isEditFamily -> presentation.detailsFacts
            .joinToString(" ").takeIf { it.isNotBlank() }
        else -> {
            val facts = presentation.factsLines.joinToString(" ").takeIf { it.isNotBlank() }
            listOfNotNull(headerMetaText, facts).joinToString(" ").takeIf { it.isNotBlank() }
        }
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
    val errorText = if (failed) presentation.outputText.ifBlank { presentation.primaryText } else ""
    // First expanded ask container: raw engine output verbatim when
    // present ([ToolPresentation.askRawOutput]); otherwise the
    // questions-only body (pending/legacy empty output, cancelled
    // asks with parsable questions). Numbered answers render in the
    // second container below — never duplicated into the first.
    val askRawText = presentation.askRawOutput.ifBlank { presentation.primaryText }
    val readTargetLines = presentation.readTargets.ifEmpty {
        listOfNotNull(presentation.readBodyLine.takeIf { it.isNotBlank() })
    }
    val readErrorLines = remember(presentation.primaryText, readTargetLines) {
        val targetSet = readTargetLines.toSet()
        presentation.primaryText.lines()
            .map { it.trim() }
            .filter { it.isNotBlank() && it !in targetSet &&
                (it.contains("Could not read", ignoreCase = true) || it.startsWith("Error:", ignoreCase = true))
            }
            .distinct()
    }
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
        isAsk -> askRawText
        failed -> errorText
        presentation.grepGroups.isNotEmpty() -> grepFullText
        else -> presentation.primaryText.ifBlank { presentation.outputText }
    }
    val hasOutput = (when {
        isAsk -> askRawText.isNotBlank() || presentation.askAnswers.isNotEmpty()
        failed -> errorText.isNotBlank()
        useMultiEdit -> presentation.editFiles.isNotEmpty() || preDiffText != null
        !presentation.diffLines.isNullOrEmpty() -> true
        presentation.grepGroups.isNotEmpty() -> true
        isRead -> readTargetLines.isNotEmpty() || readErrorLines.isNotEmpty()
        presentation.primaryText.isNotEmpty() -> true
        preDiffText != null -> true
        else -> false
    }) || presentation.images.isNotEmpty() || tool.truncated
    val outputTitle = stringResource(R.string.tool_full_view_title, displayName, stringResource(R.string.tool_output))
    val inputTitle = stringResource(R.string.tool_full_view_title, displayName, stringResource(R.string.tool_args))
    val viewerDescription = stringResource(R.string.tool_open_full_view)
    val overallLineNumbers = remember(presentation.diffLines) { diffLineNumbers(presentation.diffLines.orEmpty()) }
    val editPathRow: @Composable () -> Unit = {
        EditPathRow(
            path = singleEditPath,
            stats = overallStats,
            expanded = expanded,
            onToggle = { expanded = !expanded },
        )
    }
    val collapsedInputContent: (@Composable () -> Unit)? = when {
        isRead || isTodo || useMultiEdit -> null
        isEditFamily -> editPathRow
        collapsedText.isNotBlank() -> ({
            if (canonicalToolName == "write") {
                StartTruncatingPathText(path = collapsedText)
            } else {
                OneLinePreviewText(text = collapsedText, color = containerColor)
            }
        })
        else -> null
    }
    val expandedInputContent: (@Composable () -> Unit)? = when {
        useMultiEdit -> null
        isEditFamily -> editPathRow
        hasGenericInput && expandedText.isNotBlank() -> ({
            TextBlockBody(
                text = expandedText,
                color = syntax.output,
                markdown = inputMarkdown,
                fontStyle = if (spec.titleItalic) FontStyle.Italic else FontStyle.Normal,
                followTail = tool.running,
                initialScrollToBottom = tool.running,
                viewerContentDescription = viewerDescription,
                onViewerClick = { showInputFull = true },
            )
        })
        else -> null
    }
    val expandedOutputContent: (@Composable () -> Unit)? = if (!hasOutput) {
        null
    } else {
        ({
            when {
                isAsk -> {
                    // Future idea: one container per question (instead of
                    // a single raw-output container) once details carry
                    // per-question answers; today: raw output verbatim,
                    // then numbered answers, no added labels.
                    if (askRawText.isNotBlank()) {
                        OutputBlockSlot(truncated = tool.truncated,
                            viewerContentDescription = viewerDescription,
                            onViewerClick = { showOutputFull = true },
                        ) {
                            Text(
                                text = askRawText,
                                style = AragentMono.label,
                                color = syntax.output,
                                softWrap = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                    if (presentation.askAnswers.isNotEmpty()) {
                        OutputBlockSlot(truncated = tool.truncated,
                            viewerContentDescription = viewerDescription,
                            onViewerClick = { showAskAnswersFull = true },
                        ) {
                            Text(
                                text = presentation.askAnswers.joinToString("\n"),
                                style = AragentMono.label,
                                color = syntax.output,
                                softWrap = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                }
                failed -> {
                    OutputBlockSlot(truncated = tool.truncated,
                        followTail = tool.running,
                        initialScrollToBottom = tool.running,
                        viewerContentDescription = viewerDescription,
                        onViewerClick = { showOutputFull = true },
                    ) {
                        Text(
                            text = errorText.ifEmpty { " " },
                            style = AragentMono.label,
                            color = syntax.error,
                            softWrap = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
                useMultiEdit -> {
                    if (preDiffText != null) {
                        OutputBlockSlot(truncated = tool.truncated) {
                            Text(
                                text = preDiffText,
                                style = AragentMono.label,
                                color = syntax.output,
                                softWrap = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                    presentation.editFiles.forEachIndexed { fileIndex, file ->
                        val fileExpanded = editFileExpanded(file.path, collapsedEditFiles)
                        val fileLines = file.diffLines
                        val fileLineNumbers = diffLineNumbers(fileLines.orEmpty())
                        val fileStaged = showsStagedDiffRail(tool, fileLines)
                        // Flat file sections: a 1dp divider between files,
                        // no per-file card/border (double rounded boxes).
                        // The staged rail stays on the diff slot below:
                        // straight 3dp on neutral surfaceContainerLow,
                        // unclipped in the flat body.
                        if (fileIndex > 0) {
                            HorizontalDivider(
                                color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50),
                                thickness = 1.dp,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                        Column(modifier = Modifier.fillMaxWidth()) {
                            Box(
                                modifier = Modifier.padding(
                                    horizontal = LocalAragentSpacingTokens.current.sm,
                                    vertical = LocalAragentSpacingTokens.current.xs,
                                ),
                            ) {
                                EditPathRow(
                                    path = file.path,
                                    stats = file.stats,
                                    expanded = fileExpanded,
                                    onToggle = {
                                        collapsedEditFiles = collapsedEditFilesAfter(
                                            collapsedEditFiles,
                                            file.path,
                                            expanded = !fileExpanded,
                                        )
                                    },
                                    showToggle = !fileLines.isNullOrEmpty(),
                                )
                            }
                            if (fileExpanded && !fileLines.isNullOrEmpty()) {
                                OutputBlockSlot(truncated = tool.truncated,
                                    viewerContentDescription = viewerDescription,
                                    onViewerClick = { diffDialogPath = file.path },
                                    containerFill = if (fileStaged) {
                                        MaterialTheme.colorScheme.surfaceContainerLow
                                    } else {
                                        Color.Transparent
                                    },
                                    leadingRailColor = if (fileStaged) {
                                        stripeColors.staged
                                    } else {
                                        null
                                    },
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
                !presentation.diffLines.isNullOrEmpty() -> {
                    if (preDiffText != null) {
                        OutputBlockSlot(truncated = tool.truncated) {
                            Text(
                                text = preDiffText,
                                style = AragentMono.label,
                                color = syntax.output,
                                softWrap = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                    val diffLines = presentation.diffLines.orEmpty()
                    val staged = showsStagedDiffRail(tool, diffLines)
                    OutputBlockSlot(truncated = tool.truncated,
                        viewerContentDescription = viewerDescription,
                        onViewerClick = { diffDialogPath = singleEditPath },
                        containerFill = if (staged) {
                            MaterialTheme.colorScheme.surfaceContainerLow
                        } else {
                            null
                        },
                        leadingRailColor = if (staged) {
                            LocalAragentStripeColors.current.staged
                        } else {
                            null
                        },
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
                    OutputBlockSlot(truncated = tool.truncated,
                        viewerContentDescription = viewerDescription,
                        onViewerClick = { showOutputFull = true },
                    ) {
                        Column(modifier = Modifier.fillMaxWidth()) {
                            GrepGroupsView(
                                groups = presentation.grepGroups,
                                trailer = presentation.grepTrailer,
                                query = presentation.grepQuery,
                                color = syntax.output,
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
                                    onOpen = { showOutputFull = true },
                                )
                            }
                        }
                    }
                }
                isRead -> {
                    OutputBlockSlot(truncated = tool.truncated,
                        viewerContentDescription = viewerDescription,
                        onViewerClick = { showReadFull = true },
                    ) {
                        Column(modifier = Modifier.fillMaxWidth()) {
                            readTargetLines.forEach { line ->
                                Text(
                                    text = line,
                                    style = AragentMono.label,
                                    color = syntax.output,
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
                    OutputBlockSlot(truncated = tool.truncated,
                        viewerContentDescription = viewerDescription,
                        onViewerClick = { showOutputFull = true },
                    ) {
                        TodoBodyView(
                            presentation = presentation,
                            color = syntax.output,
                            dialogTitle = outputTitle,
                        )
                    }
                }
                presentation.primaryText.isNotEmpty() -> {
                    OutputBlockSlot(truncated = tool.truncated,
                        followTail = tool.running,
                        initialScrollToBottom = tool.running,
                        viewerContentDescription = viewerDescription,
                        onViewerClick = { showOutputFull = true },
                    ) {
                        Text(
                            text = presentation.primaryText,
                            style = AragentMono.label,
                            color = syntax.output,
                            softWrap = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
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
    Box(modifier = Modifier.fillMaxWidth()) {
        UnifiedBlockCard(
            // Flat model everywhere (in-list and standalone alike): no
            // outer rounded card/border/fill; the expanded body carries
            // the straight nested rail (error rail when failed, else the
            // neutral transcript rail). Failed tools signal via red
            // title/icon + error rail, never a full red border.
            borderColor = MaterialTheme.colorScheme.outlineVariant,
            bordered = false,
            containerFill = null,
            flat = true,
            bodyRailColor = if (failed) stripeColors.errorRail else stripeColors.rail,
            expanded = expanded,
            onToggle = { expanded = !expanded },
            title = headerTitle,
            onLongClick = { menuExpanded = true },
            headerIcon = toolIconFor(canonicalToolName),
            headerIconTint = titleColor,
            titleItalic = spec.titleItalic,
            titleColor = titleColor,
            factsText = factsText,
            factsColor = syntax.meta,
            headerExtra = {
                when {
                    isRead && readTargetLines.isNotEmpty() -> {
                        Text(
                            text = pluralStringResource(
                                R.plurals.tool_read_files_count,
                                readTargetLines.size,
                                readTargetLines.size,
                            ),
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            softWrap = false,
                            overflow = TextOverflow.Clip,
                            maxLines = 1,
                        )
                    }
                    useMultiEdit -> {
                        Text(
                            text = stringResource(R.string.tool_edit_modified_count, presentation.editFiles.size),
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            softWrap = false,
                            overflow = TextOverflow.Clip,
                            maxLines = 1,
                        )
                        DiffStatsText(stats = multiStats)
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
        DropdownMenu(
            expanded = menuExpanded,
            onDismissRequest = { menuExpanded = false },
        ) {
            AragentMenuItem(
                text = stringResource(R.string.tool_copy_input),
                textStyle = MaterialTheme.typography.labelLarge,
                onClick = {
                    copyText(presentation.inputText) { menuExpanded = false }
                },
                enabled = presentation.inputText.isNotEmpty(),
                modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
            )
            AragentMenuItem(
                text = stringResource(R.string.tool_copy_output),
                textStyle = MaterialTheme.typography.labelLarge,
                onClick = {
                    copyText(presentation.outputText) { menuExpanded = false }
                },
                enabled = presentation.outputText.isNotEmpty(),
                modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
            )
        }
        if (showInputFull && expandedText.isNotBlank()) {
            FullTextDialog(title = inputTitle, text = expandedText, markdown = inputMarkdown) { showInputFull = false }
        }
        if (showOutputFull && outputFullText.isNotBlank()) {
            FullTextDialog(title = outputTitle, text = outputFullText, markdown = false) { showOutputFull = false }
        }
        if (showAskAnswersFull && presentation.askAnswers.isNotEmpty()) {
            FullTextDialog(
                title = outputTitle,
                text = presentation.askAnswers.joinToString("\n"),
                markdown = false,
            ) { showAskAnswersFull = false }
        }
        if (showReadFull) {
            FullScreenDialog(
                title = readTargetLines.firstOrNull().orEmpty(),
                closeDescription = stringResource(R.string.read_close),
                onDismiss = { showReadFull = false },
            ) {
                Box(
                    modifier = Modifier.weight(1f).fillMaxWidth()
                        .verticalScroll(rememberScrollState())
                        .padding(LocalAragentSpacingTokens.current.md),
                ) {
                    SelectionContainer {
                        Text(
                            text = presentation.primaryText.ifEmpty { " " },
                            style = AragentMono.body,
                            color = MaterialTheme.colorScheme.onSurface,
                            softWrap = true,
                        )
                    }
                }
            }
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
                        onClick = { diffWrap = !diffWrap },
                        modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Icon(
                            imageVector = AragentIcons.Outlined.SwapHorizontal,
                            contentDescription = stringResource(R.string.diff_wrap_toggle),
                            tint = if (diffWrap) {
                                LocalStatusColors.current.warning
                            } else {
                                MaterialTheme.colorScheme.onSurfaceVariant
                            },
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


/** Shared fold duration for card bodies and the turn digest: one
 *  spec (duration + easing) drives the alpha fraction and the height
 *  together, so both stay in sync. 220ms reads smooth without feeling
 *  slow (user QA: the former 120ms was jerky). */
internal const val FOLD_DURATION_MS = 220

/** Scroll hook for folds hosted inside a reverse-layout (bottom-anchored)
 *  scrolling list. [compensate] receives the signed pixel delta the host
 *  must scroll by (positive = forward: in a reverse layout that moves
 *  content DOWN). [roomBelow] answers how many free viewport pixels exist
 *  below a root Y position (the fold's collapsed bottom): expansion
 *  compensation is budgeted to that space, and a fold sitting at the very
 *  bottom of the viewport gets none at all so its body stays visible
 *  (the list's own bottom anchor) instead of growing out of view.
 *  Absent (null) outside a list: folds still animate, without
 *  compensation. */
interface FoldScrollCompensation {
    /** Applies the signed pixel delta and returns the signed amount the
     *  list actually consumed (dispatchRawDelta can clamp at scroll
     *  boundaries and early frames). */
    fun compensate(deltaPx: Int): Int
    fun roomBelow(foldBottomRootY: Int): Int
}

val LocalFoldScrollCompensation = staticCompositionLocalOf<FoldScrollCompensation?> { null }

/** Refund callbacks of folds nested inside one fold: when an outer body
 *  is hidden or disposed, nested folds must give back scroll compensation
 *  they still hold, otherwise the list stays offset after the subtree. */
private class FoldRefundGroup {
    class Entry(val take: () -> Int, val refund: () -> Unit)

    private val entries = mutableListOf<Entry>()

    fun add(entry: Entry) {
        entries += entry
    }

    fun remove(entry: Entry) {
        entries -= entry
    }

    /** Takes (and zeroes) the outstanding compensation of every nested
     *  fold without touching the list, so an outer collapse can refund it
     *  smoothly within its own animation frames. */
    fun takeAll(): Int {
        var total = 0
        entries.toList().forEach { total += it.take() }
        return total
    }

    fun refundAll() {
        entries.toList().forEach { it.refund() }
    }

    companion object {
        fun entry(take: () -> Int, refund: () -> Unit): Entry = Entry(take, refund)
    }
}

private val LocalFoldRefundGroup = compositionLocalOf<FoldRefundGroup?> { null }

/** Minimum free viewport space below a fold's collapsed bottom before its
 *  expansion is scroll-compensated: less than one comfortable row means
 *  the body would be almost entirely below the viewport edge, so the
 *  list's bottom anchor (header moves up, body stays visible) is better. */
private val FOLD_MIN_COMPENSATION_ROOM = 48.dp

/** Shared expand/collapse fold for card bodies: the top edge stays
 *  fixed and the body grows **downward**.  Replaces AnimatedVisibility:
 *  its clip height is driven from the same [fraction] state the alpha
 *  (see [foldContentAlpha]) reads in draw phase.  Every animation frame
 *  updates the fraction and the host scroll in the same frame callback
 *  with the delta of the ACTUAL displayed height, so the header never
 *  travels with the layout anchor (a reverse-layout chat list anchors
 *  the bottom, which made the fold grow upward and look jerky), content
 *  resizing mid-animation cannot desync the scroll, and expansion stops
 *  compensating once the fold's bottom reaches the viewport edge.
 *  Content stays mounted through the exit animation and is dropped
 *  after the collapse settles.  Tween (not spring) so the fold settles
 *  exactly at its target with no residual-pixel snap on removal. */
@Composable
internal fun FoldVisibility(
    visible: Boolean,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    val compensation = LocalFoldScrollCompensation.current
    val parentRefundGroup = LocalFoldRefundGroup.current
    val childRefundGroup = remember { FoldRefundGroup() }
    val minCompensationRoomPx = with(LocalDensity.current) {
        FOLD_MIN_COMPENSATION_ROOM.roundToPx()
    }
    val fraction = remember { mutableFloatStateOf(if (visible) 1f else 0f) }
    var keepComposed by remember { mutableStateOf(false) }
    var contentHeight by remember { mutableIntStateOf(0) }
    // [0] = fold node bottom in root coordinates, updated every layout
    // (plain array: read from the animation effect only, no snapshot).
    val foldBottomRootY = remember { intArrayOf(0) }
    // Cumulative scroll compensation actually consumed for the current
    // expansion; collapse only gives back what the list took. Saved across
    // Lazy item recycling: an expanded fold scrolled out of the viewport
    // and back must still refund its share on collapse, and generic
    // composition disposal must NOT shift the feed while the user scrolls.
    var compensatedPx by rememberSaveable { mutableStateOf(0) }

    // Takes this fold's outstanding compensation plus every nested fold's
    // (zeroing them) so an outer collapse can animate the whole refund.
    val takeSubtreeOutstanding: () -> Int = {
        var total = childRefundGroup.takeAll()
        val own = compensatedPx
        compensatedPx = 0
        total += own
        total
    }

    // Gives back compensation held by this fold and every fold nested in
    // its body; idempotent so both an ancestor refund and settle call it.
    val refundSubtree: () -> Unit = {
        childRefundGroup.refundAll()
        val outstanding = compensatedPx
        val host = compensation
        if (outstanding > 0 && host != null) {
            val consumed = host.compensate(-outstanding)
            compensatedPx = (outstanding + consumed).coerceAtLeast(0)
        }
    }
    DisposableEffect(parentRefundGroup, compensation) {
        val entry = parentRefundGroup?.let {
            FoldRefundGroup.entry(takeSubtreeOutstanding, refundSubtree).also(it::add)
        }
        onDispose {
            if (entry != null) parentRefundGroup?.remove(entry)
        }
    }

    LaunchedEffect(visible) {
        val target = if (visible) 1f else 0f
        if (visible) keepComposed = true
        val start = fraction.floatValue
        if (start == target) {
            if (!visible) {
                refundSubtree()
                compensatedPx = 0
                keepComposed = false
            }
            return@LaunchedEffect
        }
        if (!visible && contentHeight == 0) {
            // Nothing measured to animate away from (empty fold restored
            // as expanded): close instantly and drop the body, refunding
            // both this fold and any nested compensation first.
            fraction.floatValue = 0f
            refundSubtree()
            compensatedPx = 0
            keepComposed = false
            return@LaunchedEffect
        }
        if (contentHeight == 0) {
            // First expansion: wait for the freshly composed body to be
            // measured once so height and scroll move together per frame.
            snapshotFlow { contentHeight }.first { it > 0 }
        }
        if (!visible) {
            // Nested folds inside the body are still composed while this
            // fold animates shut: take their outstanding compensation into
            // this collapse budget so the whole refund is smooth framewise
            // instead of a settle-time jump.
            compensatedPx += childRefundGroup.takeAll()
        }
        // Expansion budget from the collapsed position: the current node
        // bottom minus compensation already applied is where the collapsed
        // fold bottom sits in root coordinates.
        val maxCompensationPx = if (visible) {
            compensation?.roomBelow(foldBottomRootY[0] - compensatedPx) ?: Int.MAX_VALUE
        } else {
            Int.MAX_VALUE
        }
        val compensateExpand = visible && compensation != null &&
            maxCompensationPx >= minCompensationRoomPx
        val durationNanos = FOLD_DURATION_MS * 1_000_000L
        var startNanos = -1L
        var lastFraction = start
        var displayedBefore = (contentHeight * start).roundToInt()
        while (true) {
            val settled = withFrameNanos { now ->
                if (startNanos < 0L) startNanos = now
                val t = ((now - startNanos).toFloat() / durationNanos).coerceIn(0f, 1f)
                val value = start + (target - start) * FastOutSlowInEasing.transform(t)
                if (value != lastFraction) {
                    lastFraction = value
                    fraction.floatValue = value
                    val displayedNow = (contentHeight * value).roundToInt()
                    val deltaPx = displayedNow - displayedBefore
                    displayedBefore = displayedNow
                    if (deltaPx != 0 && compensation != null) {
                        if (deltaPx > 0) {
                            if (compensateExpand) {
                                val px = minOf(
                                    deltaPx,
                                    (maxCompensationPx - compensatedPx).coerceAtLeast(0),
                                )
                                if (px > 0) {
                                    val consumed = compensation.compensate(px)
                                    if (consumed > 0) compensatedPx += consumed
                                }
                            }
                        } else {
                            val px = maxOf(deltaPx, -compensatedPx)
                            if (px < 0) {
                                val consumed = compensation.compensate(px)
                                if (consumed < 0) {
                                    compensatedPx = (compensatedPx + consumed).coerceAtLeast(0)
                                }
                            }
                        }
                    }
                }
                t >= 1f
            }
            if (settled) break
        }
        fraction.floatValue = target
        if (!visible) {
            // Nested folds are about to leave composition: give back any
            // compensation they still hold while the body is hidden.
            refundSubtree()
            compensatedPx = 0
            keepComposed = false
        }
    }

    // The node is always emitted (empty when collapsed) so a parent
    // Column's spacing stays constant; dropping it would shift the rows
    // below by the inter-child gap on every toggle.
    CompositionLocalProvider(LocalFoldRefundGroup provides childRefundGroup) {
        Layout(
            modifier = modifier
                .onGloballyPositioned {
                    foldBottomRootY[0] = it.boundsInRoot().bottom.roundToInt()
                }
                .clipToBounds(),
            content = {
                if (visible || keepComposed) {
                    Box(
                        modifier = Modifier
                            .onSizeChanged { contentHeight = it.height }
                            .graphicsLayer { alpha = foldContentAlpha(fraction.floatValue) },
                    ) {
                        content()
                    }
                }
            },
        ) { measurables, constraints ->
            val placeable = measurables.firstOrNull()?.measure(constraints)
            val fullHeight = placeable?.height ?: 0
            val height = (fullHeight * fraction.floatValue).roundToInt().coerceIn(0, fullHeight)
            layout(placeable?.width ?: constraints.maxWidth, height) {
                placeable?.place(0, 0)
            }
        }
    }
}



/** Todo expanded body: counter line (active/upcoming/done with 14dp
 *  icons) over the task lines. Tree glyphs are gone; structure comes
 *  from a 16dp (`lg` token) indent per depth level plus the kept
 *  roman phase numbers and status glyphs. Line colors/decoration keep
 *  the prior todo state semantics. */
@Composable
private fun TodoBodyView(
    presentation: ToolPresentation,
    color: Color,
    dialogTitle: String,
) {
    val spacing = LocalAragentSpacingTokens.current
    val dimmedColor = MaterialTheme.colorScheme.onSurfaceVariant
    val successColor = LocalStatusColors.current.success
    val workspaceRoot = LocalWorkspaceRoot.current
    val allLines = remember(presentation.primaryText) { splitVerbatimLines(withoutTodoRemainingItemsSection(presentation.primaryText)) }
    val visibleLines = visibleVerbatimLines(allLines, keepTail = true, cap = TOOL_INLINE_LINE_CAP)
    var showFull by remember(presentation.primaryText) { mutableStateOf(false) }
    Column(modifier = Modifier.fillMaxWidth()) {
        presentation.todoCounts?.let { counts ->
            Row(
                modifier = Modifier.fillMaxWidth().padding(bottom = spacing.xs),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(spacing.sm),
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.Bolt,
                        contentDescription = null,
                        tint = LocalStatusColors.current.warning,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                    )
                    Text(
                        text = stringResource(R.string.tool_todo_active_count, counts.active),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        softWrap = false,
                        maxLines = 1,
                        overflow = TextOverflow.Clip,
                    )
                }
                // Blocked is separate from active (in-progress) above.
                if (counts.blocked > 0) {
                    Text(
                        text = stringResource(R.string.tool_todo_blocked_count, counts.blocked),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.error,
                        softWrap = false,
                        maxLines = 1,
                        overflow = TextOverflow.Clip,
                    )
                }
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.Clock,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                    )
                    Text(
                        text = stringResource(R.string.tool_todo_upcoming_count, counts.upcoming),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        softWrap = false,
                        maxLines = 1,
                        overflow = TextOverflow.Clip,
                    )
                }
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.Check,
                        contentDescription = null,
                        tint = successColor,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                    )
                    Text(
                        text = stringResource(R.string.tool_todo_done_count, counts.done),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        softWrap = false,
                        maxLines = 1,
                        overflow = TextOverflow.Clip,
                    )
                }
            }
        }
        visibleLines.forEach { line ->
            val state = todoLineState(line, presentation.todoBeforeDoneTitles)
            val lineColor = when {
                isTodoErrorLine(line) -> color
                state == TodoLineState.DoneBefore || state == TodoLineState.Pending -> dimmedColor
                state == TodoLineState.DoneJustNow -> successColor
                else -> color
            }
            val statusString = todoIconStatus(line, state)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = spacing.lg * todoLineDepth(line, presentation.todoBeforeDoneTitles)),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(spacing.sm),
            ) {
                // Square/check/green-check glyphs, same set as the bar;
                // phase-header rows (null status) render text only.
                if (statusString != null) {
                    TodoStatusIcon(status = statusString)
                }
                Text(
                    text = todoDisplayText(line, workspaceRoot),
                    style = AragentMono.label.copy(
                        textDecoration = if (!isTodoErrorLine(line) && state == TodoLineState.DoneJustNow) {
                            TextDecoration.LineThrough
                        } else {
                            TextDecoration.None
                        },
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



/** Grep expanded body: per-file header with match count, matches under
 *  it with the literal query substring highlighted, head-capped at
 *  [TOOL_INLINE_MATCH_CAP] matches (per-file headers preserved; groups
 *  past the cap are hidden whole). A single group whose file is the
 *  searched path drops its header — the card header already shows it
 *  ([shouldHideGrepGroupHeader]). Trailer lines render after. */
@Composable
private fun GrepGroupsView(
    groups: List<GrepFileGroup>,
    trailer: List<String>,
    query: String?,
    color: Color,
    searchPath: String? = null,
) {
    val syntax = LocalToolSyntaxColors.current
    val highlightStyle = SpanStyle(
        background = MaterialTheme.colorScheme.surfaceContainerHigh,
        color = LocalStatusColors.current.warning,
    )
    var renderedMatches = 0
    Column(modifier = Modifier.fillMaxWidth()) {
        groups.forEach { group ->
            if (renderedMatches >= TOOL_INLINE_MATCH_CAP) return@forEach
            if (!shouldHideGrepGroupHeader(groups.size, group.file, searchPath)) {
                Text(
                    text = "${group.file} (${group.matches.size})",
                    style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                    color = MaterialTheme.colorScheme.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            group.matches.forEach { match ->
                if (renderedMatches >= TOOL_INLINE_MATCH_CAP) return@forEach
                renderedMatches++
                val gutterText = "${match.lineNo}${match.marker} "
                val annotated = remember(match, query) {
                    buildAnnotatedString {
                        withStyle(SpanStyle(color = syntax.gutter)) { append(gutterText) }
                        append(match.text)
                        highlightRanges(match.text, query).forEach { range ->
                            addStyle(highlightStyle, gutterText.length + range.first, gutterText.length + range.last + 1)
                        }
                    }
                }
                Text(
                    text = annotated,
                    style = AragentMono.label,
                    color = color,
                    softWrap = true,
                    modifier = Modifier.fillMaxWidth().padding(start = LocalAragentSpacingTokens.current.lg),
                )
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

/** Todo status glyph (user QA): hollow square = pending, hollow square
 *  with a filled center dot = in-progress (bright, distinct from the
 *  checked states), GREEN square+check = completed. Blocked keeps the
 *  error `!` in a square frame via CheckBoxOutline tinted error;
 *  abandoned dims the outline. Single source for the todo floating bar
 *  and the todo tool-card body. */
@Composable
fun TodoStatusIcon(status: String, modifier: Modifier = Modifier) {
    val colors = MaterialTheme.colorScheme
    val (icon, tint) = when (status) {
        "completed" -> AragentIcons.Outlined.CheckBoxChecked to LocalStatusColors.current.success
        "in_progress" -> AragentIcons.Outlined.CheckBoxOutline to colors.onSurface
        "blocked" -> AragentIcons.Outlined.CheckBoxOutline to colors.error
        "abandoned" -> AragentIcons.Outlined.CheckBoxOutline to colors.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60)
        else -> AragentIcons.Outlined.CheckBoxOutline to colors.onSurfaceVariant.copy(alpha = AragentAlpha.alpha75)
    }
    val iconSize = LocalAragentDimensTokens.current.iconSm
    Box(modifier = modifier.size(iconSize)) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(iconSize),
        )
        if (status == "in_progress") {
            // Filled center dot inside the hollow square: in-progress
            // reads at a glance, distinct from pending (empty) and
            // completed (green check).
            Box(
                modifier = Modifier
                    .align(Alignment.Center)
                    .size(5.dp)
                    .background(tint, CircleShape),
            )
        }
        if (status == "blocked") {
            // Error `!` inside the square frame (empty checkbox alone
            // carried no blocked signal).
            Text(
                text = "!",
                color = tint,
                style = MaterialTheme.typography.labelSmall,
                fontWeight = FontWeight.Bold,
                modifier = Modifier.align(Alignment.Center),
            )
        }
    }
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
    val root = parseToolJsonObject(detailsJson) ?: return emptyList()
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

/** Diff gutter width: measured digit width × (digits + the `|`
 *  separator char) + small padding, never below 32dp; grows steadily
 *  for 4+ digit line numbers. Digit width is measured by the caller
 *  (needs a [androidx.compose.ui.text.TextMeasurer]) so this formula
 *  stays pure and unit-testable. */
internal fun diffGutterWidthDp(digitWidthDp: Dp, gutterDigits: Int): Dp =
    maxOf(32.dp, digitWidthDp * (gutterDigits + 1) + 4.dp)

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
    val expandGap: (Int) -> Unit = { index ->
        if (onGapExpanded != null) {
            onGapExpanded(index)
        } else {
            internalGaps[index] = (internalGaps[index] ?: 0) + DIFF_GAP_EXPAND_STEP
        }
    }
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
    // Code column start (sign + gutter); hunk headers and fold gaps pad
    // to it so everything aligns on one column.
    val codeColumnStart = signWidth + if (numbered) gutterWidth else 0.dp
    Column(modifier = if (softWrap) modifier.fillMaxWidth() else modifier) {
        rows.forEach { row ->
            when (row) {
                is DiffDisplayRow.Gap -> {
                    Row(
                        // Conditional fill like Line rows: inside a
                        // horizontal-scroll row an unconditional
                        // fillMaxWidth would measure against infinite
                        // width.
                        modifier = Modifier
                            .then(if (softWrap) Modifier.fillMaxWidth() else Modifier)
                            .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
                            .padding(horizontal = spacing.sm)
                            .clickable { expandGap(row.gapIndex) },
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box(modifier = Modifier.width(codeColumnStart))
                        Text(
                            text = stringResource(R.string.diff_hidden_lines, row.hidden),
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
                        // Standalone fold ellipsis aligns at the code
                        // column (sign + gutter spacer), like hunk
                        // headers and fold gaps, not in a code cell
                        // with a sign/number.
                        Row(
                            modifier = Modifier
                                .then(if (softWrap) Modifier.fillMaxWidth() else Modifier)
                                .padding(horizontal = spacing.sm),
                        ) {
                            Box(modifier = Modifier.width(codeColumnStart))
                            Text(
                                text = line.text,
                                style = AragentMono.label,
                                color = syntax.meta,
                                softWrap = softWrap,
                                modifier = if (softWrap) Modifier.weight(1f) else Modifier,
                            )
                        }
                    } else {
                        val sign = when (line.kind) {
                            DiffKind.Added -> "+"
                            DiffKind.Removed -> "-"
                            DiffKind.Context -> " "
                        }
                        val numberPart = displayNumber?.let { "$it|" } ?: ""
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
                            DiffKind.Added -> stripeColors.diffAdded.copy(alpha = 0.10f)
                            DiffKind.Removed -> stripeColors.diffRemoved.copy(alpha = 0.10f)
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
                                            width = 3.dp,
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
 *  synthesized diff when the args describe an edit, else the raw args
 *  under an Arguments label with copy action. Both forms sit in the
 *  shared [BlockStack]: diffs in an Output slot alone, raw args in an
 *  Input label slot + Output slot, so the body wraps, scrolls within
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
    val viewerDescription = stringResource(R.string.tool_open_full_view)
    val fullTitle = stringResource(R.string.tool_full_view_title, toolName, label)
    val markdown = ToolRendererRegistry.specFor(toolName).payloadMarkdown
    BlockStack(modifier = modifier.fillMaxWidth()) {
        if (!lines.isNullOrEmpty()) {
            OutputBlockSlot(
                viewerContentDescription = viewerDescription,
                onViewerClick = { showFull = true },
                nestedScrollGate = false,
            ) {
                DiffLinesView(lines = lines.orEmpty())
            }
        } else {
            BlockSlot(role = BlockRole.Input) {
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
            }
            if (args.isNotEmpty()) {
                OutputBlockSlot(
                    viewerContentDescription = viewerDescription,
                    onViewerClick = { showFull = true },
                    nestedScrollGate = false,
                ) {
                    // Args render as markdown (user QA); ask keeps the
                    // verbatim mono preview. Both wrap by width and
                    // scroll vertically in the shared bounded body —
                    // no horizontal scroll in tool containers (§1.1).
                    if (!markdown) {
                        SelectionContainer {
                            Text(
                                text = args,
                                style = AragentMono.body,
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
    if (showFull && (!lines.isNullOrEmpty() || args.isNotEmpty())) {
        if (!lines.isNullOrEmpty()) {
            FullScreenDialog(
                title = fullTitle,
                closeDescription = stringResource(R.string.diff_close),
                onDismiss = { showFull = false },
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
            ) { showFull = false }
        }
    }
}


internal fun toolIconFor(name: String): ImageVector =
    // `think` shares the ThinkingBlock psychology glyph so the Think
    // tool card and inline thinking read as one family.
    if (name.equals("think", ignoreCase = true)) {
        AragentIcons.Outlined.Psychology
    } else {
        when (ToolRendererRegistry.specFor(name).iconKind) {
            ToolIconKind.Terminal -> AragentIcons.Outlined.Terminal
            ToolIconKind.Description -> AragentIcons.Outlined.Description
            ToolIconKind.Edit -> AragentIcons.Outlined.EditNote
            ToolIconKind.Todo -> AragentIcons.Outlined.TodoChecklist
            ToolIconKind.Search -> Icons.Outlined.Search
            ToolIconKind.Code -> AragentIcons.Outlined.Code
            ToolIconKind.Chat -> AragentIcons.AutoMirrored.Outlined.Chat
            ToolIconKind.Build -> Icons.Outlined.Build
        }
    }
