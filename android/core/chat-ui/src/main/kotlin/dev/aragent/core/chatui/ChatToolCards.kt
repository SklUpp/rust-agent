package dev.aragent.core.chatui

import android.graphics.BitmapFactory
import android.util.Base64
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.background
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
import androidx.compose.foundation.layout.FlowRow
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
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.ProvidableCompositionLocal
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateMapOf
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
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.Dp
import dev.aragent.core.ui.AragentAlpha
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
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext


/**
 * Elapsed label for a finished, non-error tool, in the shared OMP
 * `formatDuration` scale (Formatters.kt; OMP packages/utils/src/format.ts:10-27)
 * also used by the turn footer. Null while running/failed, when either
 * instant is missing/non-positive, or when the elapsed time is zero
 * or negative. Sub-second positive elapsed renders as `Nms`.
 */
internal fun toolElapsedLabel(tool: ToolRun): String? =
    if (tool.running || tool.isError) null else toolPillLabel(tool, nowMs = 0L)


/** Container shape for a block carrying a leading stripe: while
 *  the stripe is [active] the start corners square off (0dp) so the
 *  stripe meets a flush wall, and the end corners keep [radius]; when
 *  inactive every corner is [radius]. The start corner animates
 *  between the two so toggling the stripe (e.g. a session row becoming
 *  current) squares/rounds smoothly. Apply at container [Surface]/
 *  clip sites whose content has a real leading stripe; inset stripe
 *  bars inside a row (thinking header) have no container shape and
 *  do not use this. */
@Composable
fun stripeAwareShape(active: Boolean, radius: Dp = 14.dp): Shape {
    val start by animateDpAsState(
        targetValue = if (active) 0.dp else radius,
        animationSpec = spring(stiffness = Spring.StiffnessMediumLow),
        label = "stripe-corner",
    )
    return RoundedCornerShape(topStart = start, bottomStart = start, topEnd = radius, bottomEnd = radius)
}

/** Header title style for a tool card: the `think` tool renders italic
 *  (mirroring the inline thinking block); every other tool keeps [base]. */
internal fun toolTitleStyle(base: TextStyle, toolName: String): TextStyle =
    if (toolName.equals("think", ignoreCase = true)) {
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
 *  `-` (not digit-digit), `=`, `,`, `$`, `"`, `'`, backtick, `(`, `|`,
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
 *  There is no pending or cancelled flag on [ToolRun]: a benign skip
 *  (cancelled/aborted error, see [ToolRun.isBenignSkip]) is the
 *  pending/neutral case. */
internal enum class ToolStatusKind { Running, Succeeded, Failed, Pending }

internal fun toolStatusKind(tool: ToolRun): ToolStatusKind = when {
    tool.running -> ToolStatusKind.Running
    tool.isError && !tool.isBenignSkip() -> ToolStatusKind.Failed
    tool.isError -> ToolStatusKind.Pending
    else -> ToolStatusKind.Succeeded
}

/** Aggregate for grouped cards and the turn digest: running wins, then
 *  any failure, then all-done; anything else (empty, only benign skips,
 *  or a succeeded/pending mix) stays neutral. */
internal fun aggregateToolStatusKind(tools: List<ToolRun>): ToolStatusKind = when {
    tools.any { it.running } -> ToolStatusKind.Running
    tools.any { toolStatusKind(it) == ToolStatusKind.Failed } -> ToolStatusKind.Failed
    tools.isNotEmpty() && tools.all { toolStatusKind(it) == ToolStatusKind.Succeeded } ->
        ToolStatusKind.Succeeded
    else -> ToolStatusKind.Pending
}

/** Grouped child label dimming: running/pending children render dimmed
 *  (onSurfaceVariant), succeeded children normal onSurface text, failed
 *  children keep error styling. */
internal fun groupedChildLabelDimmed(kind: ToolStatusKind): Boolean =
    kind == ToolStatusKind.Running || kind == ToolStatusKind.Pending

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

/** Time pill for one tool. Finished tools render a static label (the
 *  ticker is never read); running tools subscribe to the ticker here,
 *  in the leaf, via [derivedStateOf] so tick recompositions stay
 *  scoped to this pill — and are skipped entirely while the formatted
 *  label is unchanged. The header expander is NOT merged into the
 *  pill: the header stacks [HeaderExpandIconButton] directly below
 *  this pill, glued with no gap (user QA). */
@Composable
internal fun ToolTimePill(
    tool: ToolRun,
    modifier: Modifier = Modifier,
) {
    if (!tool.running) {
        // The finished branch of toolPillLabel ignores nowMs.
        val label = toolPillLabel(tool, nowMs = 0L)
        if (label != null) {
            TimePill(label = label, modifier = modifier)
        }
        return
    }
    val nowState = rememberTickerNowMsState()
    val label by remember(tool, nowState) {
        derivedStateOf { toolPillLabel(tool, nowState.value) }
    }
    val currentLabel = label
    if (currentLabel != null) {
        TimePill(label = currentLabel, modifier = modifier)
    }
}

/** Label of a grouped child row: its collapsed input when present; a todo
 *  (blank collapsed input by design) falls back to its facts (`op`,
 *  progress) joined ` | ` so grouped todo calls stay distinguishable;
 *  anything else falls back to the header verb. */
internal fun groupedChildLabel(toolName: String, presentation: ToolPresentation): String {
    if (presentation.collapsedInput.isNotBlank()) return presentation.collapsedInput
    if (toolName.equals("todo", ignoreCase = true)) {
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
/** Header expand toggle stacked directly under [ToolTimePill] as a
 *  glued cell (user QA): the button overlaps the pill's bottom edge
 *  by 12dp so the chevron glyph nearly touches the pill — the
 *  48dp touch target is retained, only the visual gap closes.
 *  Toggles [headerExpanded] between the collapsed single-line header
 *  and the expanded FlowRow header; tap is consumed here and never
 *  reaches the card tap that toggles the block. */
@Composable
internal fun HeaderExpandIconButton(contentShown: Boolean, onClick: () -> Unit, modifier: Modifier = Modifier) {
    val description = stringResource(
        if (contentShown) R.string.tool_collapse_header else R.string.tool_expand_header,
    )
    IconButton(
        onClick = onClick,
        // Offset up into the pill's bottom edge: glyphs nearly touch
        // (user QA) while the 48dp hit area is preserved.
        modifier = modifier.size(LocalAragentDimensTokens.current.touchTarget).offset(y = (-12).dp),
    ) {
        ChevronGlyph(
            expanded = contentShown,
            modifier = Modifier.semantics { contentDescription = description },
        )
    }
}

/** Trailing ` | [+N/−M]` header segment with colored parts; no-op when empty. */
private fun AnnotatedString.Builder.appendDiffStats(
    stats: DiffStats,
    addedColor: Color,
    removedColor: Color,
) {
    if (stats.added <= 0 && stats.removed <= 0) return
    append(" [")
    if (stats.added > 0) {
        withStyle(SpanStyle(color = addedColor)) {
            append("+${stats.added}")
        }
    }
    if (stats.added > 0 && stats.removed > 0) append("/")
    if (stats.removed > 0) {
        withStyle(SpanStyle(color = removedColor)) {
            append("−${stats.removed}")
        }
    }
    append("]")
}

@OptIn(ExperimentalFoundationApi::class, ExperimentalLayoutApi::class)
@Composable
fun ToolExecutionCard(
    tool: ToolRun,
    @Suppress("UNUSED_PARAMETER") showTimestamp: Boolean = true,
    /** Turn-level stop (`turn.cancel`) for a running Bash tool; null
     *  hides the stop button. There is no per-tool cancel API. */
    onStopTurn: (() -> Unit)? = null,
) {
    var expanded by rememberSaveable(tool.id) { mutableStateOf(false) }
    var menuExpanded by rememberSaveable(tool.id) { mutableStateOf(false) }
    var headerExpanded by rememberSaveable(tool.id) { mutableStateOf(false) }
    LaunchedEffect(expanded) { if (!expanded) headerExpanded = false }
    val benign = tool.isBenignSkip()
    val failed = tool.isError && !benign
    val resources = LocalContext.current.resources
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
    ) {
        buildToolPresentation(
            tool,
            readFilesLabel = { count -> resources.getQuantityString(R.plurals.tool_read_files_count, count, count) },
            grepMatchesLabel = { count -> resources.getQuantityString(R.plurals.tool_grep_matches_count, count, count) },
            grepSkippedLabel = { count -> resources.getQuantityString(R.plurals.tool_grep_skipped_count, count, count) },
        )
    }
    val accent = when {
        failed -> MaterialTheme.colorScheme.error
        tool.running -> LocalStatusColors.current.warning
        toolStatusKind(tool) == ToolStatusKind.Pending ->
            MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60)
        else -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    // Ask header is a blank tap row (pill only); its content lives in
    // the expanded body. Todo keeps a text header. Cancelled ask:
    // the HEADER row itself turns red (user QA) — no `cancelled: …`
    // text inside the content container (see ToolRun.isCancelledAsk).
    val askCancelled = tool.isCancelledAsk(benign)
    val blankHeader = tool.name.equals("ask", ignoreCase = true) && !askCancelled
    val titleColor = if (askCancelled) MaterialTheme.colorScheme.error else accent
    val copyText = rememberClipboardCopy()
    val statusColors = LocalStatusColors.current

    // No animateContentSize here (user QA): nested inside the digest
    // fold tween it compounded into a slow pull-up of blocks below on
    // expand/collapse. FoldVisibility owns the body animation alone.
    Box(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clip(MaterialTheme.shapes.small)
                .background(MaterialTheme.colorScheme.surfaceContainer)
                .combinedClickable(
                    onClick = { expanded = !expanded },
                    onLongClick = { menuExpanded = true },
                )
                .heightIn(min = 20.dp)
                .padding(horizontal = LocalAragentSpacingTokens.current.sm),
            verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
        ) {
            val expandStateDescription = stringResource(if (expanded) R.string.tool_collapse_details else R.string.tool_expand_details)
            val proposedLabel = stringResource(R.string.tool_proposed)
            val diffStats = diffStatsOf(presentation.diffLines)
            val showsProposed = showsProposedDiffSegment(tool, presentation.diffLines)
            val isBashTool = tool.name.equals("bash", ignoreCase = true) ||
                tool.name.equals("shell", ignoreCase = true)
            val isEvalTool = tool.name.equals("eval", ignoreCase = true)
            val useFullCommand = (isBashTool || isEvalTool) && presentation.fullCommand.isNotBlank()
            val headerNameText = presentation.headerName.ifBlank { presentation.header }
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(topStart = 14.dp, topEnd = 14.dp))
                    // Blank ask header collapsed is a pill-only bar: keep
                    // it compact instead of a 48dp empty slab (user QA
                    // screenshot: empty block, content only on expand).
                    .heightIn(min = if (blankHeader && !expanded) 28.dp else LocalAragentDimensTokens.current.touchTarget)
                    .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.sm)
                    .semantics { stateDescription = expandStateDescription },
                // Collapsed header stays centered in the 48dp band.
                // An expanded (multi-line) header pins to the top so
                // the tool icon and name stay on the first line
                // instead of drifting to the middle of the grown
                // block (user QA); the Row below top-aligns its
                // children for the same reason.
                verticalArrangement = if (expanded) Arrangement.Top else Arrangement.Center,
            ) {
                // Header states (user QA redesign): collapsed = one
                // line, name + joiner + all segments + stats, ellipsis.
                // Expanded = FlowRow of segments wrapping under the
                // header line by line (name pinned first, never
                // scrolled); a segment that still cannot fit (bash
                // full command) scrolls horizontally on its own. The
                // expand button shows only while the block is expanded
                // AND the collapsed header actually overflows (argument
                // doesn't fit — e.g. hidden for short Read headers);
                // header is collapsed by default on block expand.
                val workspaceRoot = LocalWorkspaceRoot.current
                fun headerSegmentDisplay(segment: String): String =
                    if (segment.startsWith("$ ")) {
                        "$ " + segment.drop(2).withoutWorkspaceRoot(workspaceRoot)
                    } else {
                        segment.withoutWorkspaceRoot(workspaceRoot)
                    }
                fun nameAnnotated(): androidx.compose.ui.text.AnnotatedString =
                    buildAnnotatedString {
                        withStyle(
                            SpanStyle(
                                fontWeight = FontWeight.SemiBold,
                                fontStyle = if (tool.name.equals("think", ignoreCase = true)) FontStyle.Italic else FontStyle.Normal,
                                color = titleColor,
                            ),
                        ) {
                            append(headerNameText)
                        }
                    }
                val segmentStyle = toolTitleStyle(MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Normal), tool.name)
                val restPlain = buildString {
                    presentation.headerSegments.drop(1).forEach { segment ->
                        append(" | ")
                        append(headerSegmentDisplay(segment))
                    }
                    presentation.factsLines.forEach { fact ->
                        append(" | ")
                        append(fact)
                    }
                }
                var headerOverflow by remember(tool.id) { mutableStateOf(false) }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = if (expanded) Alignment.Top else Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                ) {
                    if (!blankHeader) {
                        Icon(
                            imageVector = toolIconFor(tool.name),
                            contentDescription = null,
                            tint = titleColor,
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                        )
                        val firstSegment = presentation.headerSegments.firstOrNull()
                        if (expanded && headerExpanded) {
                            FlowRow(
                                modifier = Modifier.weight(1f),
                                // No horizontal spacedBy: segments already carry
                                // " | " prefixes (avoid double spacing, review nit).
                                verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                            ) {
                                Text(text = nameAnnotated(), style = segmentStyle, color = MaterialTheme.colorScheme.onSurface)
                                if (useFullCommand) {
                                    // Eval first segment IS the language
                                    // when present (segment builder:
                                    // language ?: collapsedInput, and eval
                                    // collapsedInput derives only from the
                                    // language arg — absent language means
                                    // no segment at all). Render it before
                                    // the command; separator before the
                                    // command is " | " after a language
                                    // segment, else the collapsed joiner.
                                    val evalLanguage = if (isEvalTool) firstSegment else null
                                    if (evalLanguage != null) {
                                        Text(
                                            text = presentation.headerFirstJoiner + insertHeaderBreaks(headerSegmentDisplay(evalLanguage)),
                                            style = segmentStyle,
                                            color = MaterialTheme.colorScheme.onSurface,
                                        )
                                    }
                                    Text(
                                        text = if (evalLanguage != null) " | " else presentation.headerFirstJoiner,
                                        style = segmentStyle,
                                        color = MaterialTheme.colorScheme.onSurface,
                                    )
                                    Box(modifier = Modifier.horizontalScroll(rememberScrollState())) {
                                        // No maxLines cap: fullCommand keeps raw
                                        // newlines (review P1); softWrap=false +
                                        // horizontal scroll preserves every line.
                                        Text(
                                            text = presentation.fullCommand,
                                            style = AragentMono.label,
                                            color = MaterialTheme.colorScheme.onSurface,
                                            softWrap = false,
                                        )
                                    }
                                } else {
                                    if (firstSegment != null) {
                                        Text(
                                            text = presentation.headerFirstJoiner + insertHeaderBreaks(headerSegmentDisplay(firstSegment)),
                                            style = segmentStyle,
                                            color = MaterialTheme.colorScheme.onSurface,
                                        )
                                    }
                                    presentation.headerSegments.drop(1).forEach { segment ->
                                        val display = headerSegmentDisplay(segment)
                                        if (display.isNotEmpty() && display.all { it.isDigit() }) {
                                            // Bare-digit argument (glob count): icon +
                                            // tnum digit cue the hierarchy without
                                            // spending state color (user research A).
                                            Row(
                                                verticalAlignment = Alignment.CenterVertically,
                                                horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                                            ) {
                                                Text(text = " | ", style = segmentStyle, color = MaterialTheme.colorScheme.onSurface)
                                                Icon(
                                                    imageVector = AragentIcons.Outlined.BarChart,
                                                    contentDescription = null,
                                                    tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60),
                                                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                                                )
                                                Text(text = display, style = segmentStyle.tnum, color = MaterialTheme.colorScheme.onSurface)
                                            }
                                        } else {
                                            Text(
                                                text = " | " + insertHeaderBreaks(display),
                                                style = segmentStyle,
                                                color = MaterialTheme.colorScheme.onSurface,
                                            )
                                        }
                                    }
                                }
                                // Facts + stats shared: the old command-only
                                // branch dropped cwd/timeout/pty facts and
                                // diff stats visible in the collapsed header.
                                presentation.factsLines.forEach { fact ->
                                    Text(
                                        text = " | " + insertHeaderBreaks(fact),
                                        style = segmentStyle,
                                        color = MaterialTheme.colorScheme.onSurface,
                                    )
                                }
                                if (showsProposed) {
                                    Text(
                                        text = " | $proposedLabel",
                                        style = segmentStyle,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                } else if (diffStats.added > 0 || diffStats.removed > 0) {
                                    Text(
                                        text = buildAnnotatedString {
                                            appendDiffStats(
                                                stats = diffStats,
                                                addedColor = statusColors.success,
                                                removedColor = MaterialTheme.colorScheme.error,
                                            )
                                        },
                                        style = segmentStyle,
                                        color = MaterialTheme.colorScheme.onSurface,
                                    )
                                }
                            }
                        } else {
                            Text(
                                text = buildAnnotatedString {
                                    append(nameAnnotated())
                                    if (firstSegment != null) {
                                        append(presentation.headerFirstJoiner)
                                        append(headerSegmentDisplay(firstSegment))
                                    }
                                    append(restPlain)
                                    if (showsProposed) {
                                        withStyle(SpanStyle(color = MaterialTheme.colorScheme.onSurfaceVariant)) {
                                            append(" | ")
                                            append(proposedLabel)
                                        }
                                    } else {
                                        appendDiffStats(
                                            stats = diffStats,
                                            addedColor = statusColors.success,
                                            removedColor = MaterialTheme.colorScheme.error,
                                        )
                                    }
                                },
                                style = segmentStyle,
                                color = MaterialTheme.colorScheme.onSurface,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                onTextLayout = { headerOverflow = it.hasVisualOverflow },
                                modifier = Modifier.weight(1f),
                            )
                        }
                        // Time pill at the right edge; the header
                        // expand button stacks directly below it,
                        // glued with no gap (user QA), shown only
                        // while the block is expanded AND the
                        // collapsed header overflows. Elements never
                        // overlap each other; the taller trailing
                        // column may grow the header band over the
                        // block background.
                        val headerExpandable = expanded && (headerExpanded || headerOverflow)
                        Column(horizontalAlignment = Alignment.End) {
                            ToolTimePill(tool)
                            if (headerExpandable) {
                                HeaderExpandIconButton(
                                    contentShown = headerExpanded,
                                    onClick = { headerExpanded = !headerExpanded },
                                )
                            }
                        }
                        if (isBashTool && tool.running && onStopTurn != null) {
                            IconButton(
                                onClick = onStopTurn,
                                modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                            ) {
                                Icon(
                                    imageVector = AragentIcons.Outlined.Stop,
                                    contentDescription = stringResource(R.string.stop_command),
                                    tint = MaterialTheme.colorScheme.error,
                                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                                )
                            }
                        }
                    } else {
                        // Ask blank header: pill only, NO expand button
                        // (audit Req4b: the button toggled header state
                        // which blankHeader bodies ignore — dead control).
                        Spacer(modifier = Modifier.weight(1f))
                        ToolTimePill(tool)
                    }
                }
            }
            FoldVisibility(visible = expanded) {
                Box(modifier = Modifier.padding(bottom = LocalAragentSpacingTokens.current.sm)) {
                    Column {
                        ExpandedToolPreview(
                            presentation = presentation,
                            isError = failed,
                            truncated = tool.truncated,
                            toolId = tool.id,
                            isShell = isBashTool,
                            toolRunning = tool.running,
                            toolName = tool.name,
                        )
                    }
                }
            }
        }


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
    }
}


/** Shared expand/collapse fold for card bodies: tween height change
 *  whose fraction also drives content alpha (see [foldContentAlpha]),
 *  so text stays invisible until the block is mostly expanded and is
 *  gone before a collapse finishes. Content stays mounted through
 *  the exit animation. Tween (not spring) so the fold settles
 *  exactly at its target with no residual-pixel snap on removal,
 *  and the follow-block pull-up stays fast (user QA). */
@Composable
internal fun FoldVisibility(
    visible: Boolean,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    val fraction by animateFloatAsState(
        targetValue = if (visible) 1f else 0f,
        animationSpec = tween(durationMillis = 120),
        label = "fold-fraction",
    )
    AnimatedVisibility(
        visible = visible,
        modifier = modifier,
        enter = expandVertically(animationSpec = tween(durationMillis = 120)),
        exit = shrinkVertically(animationSpec = tween(durationMillis = 120)),
    ) {
        // Alpha read deferred to the draw phase (graphicsLayer lambda):
        // reading fraction in composition would recompose the whole
        // body subtree on every animation frame.
        Box(modifier = Modifier.graphicsLayer { alpha = foldContentAlpha(fraction) }) {
            content()
        }
    }
}



/** Divider between the body's introductory section (args/code/target
 *  in the body, never the header) and the execution output (user QA):
 *  short rule, `Output` label near the left, long rule to the edge —
 *  `---Output----------`. */
@Composable
private fun OutputDivider() {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = LocalAragentSpacingTokens.current.sm),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        HorizontalDivider(
            modifier = Modifier.weight(0.25f),
            color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50),
        )
        Spacer(modifier = Modifier.width(LocalAragentSpacingTokens.current.sm))
        Text(
            text = stringResource(R.string.tool_output),
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
        )
        Spacer(modifier = Modifier.width(LocalAragentSpacingTokens.current.sm))
        HorizontalDivider(
            modifier = Modifier.weight(1f),
            color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50),
        )
    }
}
/** Expanded body, unified for single cards, grouped children and
 *  digest-hosted cards. Sections in order: target row ONLY when the full
 *  [ToolPresentation.targetLine] differs from the collapsed header segment
 *  ([shouldShowExpandedTarget]; workspace-root stripped; never for
 *  read/bash/shell — the header carries their target), payload ([ToolPresentation.argsText] — write content /
 *  think thoughts / eval code / apply_patch input — capped like the
 *  primary body, divider above iff the Target row is present), then the
 *  existing body views (diff / grep groups / primary text). Facts live in
 *  the collapsed header, not here. Shell primary output is tail-kept;
 *  payloads stay head-kept. Payload and diff are capped at
 *  [EXPANDED_LINE_CAP] lines with a ShowAll disclosure; diff context gaps
 *  fold only while the tool is not running.
 *  For edit/apply_patch with a diff, any differing text (primaryText, else
 *  the error outputText) renders BEFORE the diff under a divider, so the
 *  diff stays last. Non-edit diff tools keep the failed secondary text
 *  after the diff.
 *  Images and the truncated-output notice close the preview. */
@Composable
private fun ExpandedToolPreview(
    presentation: ToolPresentation,
    isError: Boolean,
    truncated: Boolean = false,
    toolId: String? = null,
    isShell: Boolean = false,
    toolRunning: Boolean = false,
    toolName: String = "",
) {
    val outputColor = if (isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface
    val diffLines = presentation.diffLines
    var showAllLines by rememberSaveable(toolId, presentation.outputText.length) { mutableStateOf(false) }
    var showAllPayload by rememberSaveable(toolId, presentation.argsText.length) { mutableStateOf(false) }
    var showAllDiff by rememberSaveable(toolId, diffLines?.size ?: 0) { mutableStateOf(false) }
    var diffGapExpanded by remember(toolId, presentation.diffLines) { mutableStateOf<Map<Int, Int>>(emptyMap()) }
    var showDiffFullView by rememberSaveable(toolId, diffLines?.size ?: 0) { mutableStateOf(false) }
    var diffWrap by rememberSaveable(toolId) { mutableStateOf(true) }
    val showTarget = shouldShowExpandedTarget(presentation, isShell, toolName)
    val hasHeaderSection = showTarget
    // Eval code already shows in the flowing full header; the body
    // keeps only eval output (no duplicated code section).
    val showPayload = presentation.argsText.isNotBlank() &&
        !(toolName.equals("eval", ignoreCase = true) && presentation.fullCommand.isNotBlank())
    Column(modifier = Modifier.fillMaxWidth().padding(horizontal = LocalAragentSpacingTokens.current.lg), verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm)) {
        if (showTarget) {
            val root = LocalWorkspaceRoot.current
            val displayTarget = if (presentation.targetLine.startsWith("$ ")) {
                "$ " + presentation.targetLine.removePrefix("$ ").withoutWorkspaceRoot(root)
            } else {
                presentation.targetLine.withoutWorkspaceRoot(root)
            }
            Text(
                text = displayTarget,
                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Normal),
                color = MaterialTheme.colorScheme.onSurface,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
                softWrap = true,
                modifier = Modifier.fillMaxWidth(),
            )
        }
        if (showPayload) {
            if (hasHeaderSection) {
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50))
            }
            CappedVerbatimSection(
                text = presentation.argsText,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                showAll = showAllPayload,
                onShowAll = { showAllPayload = true },
                wrap = toolName.equals("write", ignoreCase = true),
                fontStyle = if (toolName.equals("think", ignoreCase = true)) FontStyle.Italic else FontStyle.Normal,
                markdown = !toolName.equals("ask", ignoreCase = true),
            )
        }
        if (!diffLines.isNullOrEmpty()) {
            val isEditFamily = toolName.equals("edit", ignoreCase = true) ||
                toolName.equals("apply_patch", ignoreCase = true) ||
                toolName.equals("ast_edit", ignoreCase = true)
            if (isEditFamily) {
                val diffRendering = diffLines.joinToString("\n") { line ->
                    val num = line.number?.let { "$it|" } ?: ""
                    when (line.kind) {
                        DiffKind.Added -> "+$num${line.text}"
                        DiffKind.Removed -> "-$num${line.text}"
                        DiffKind.Context -> " $num${line.text}"
                    }
                }
                val preDiffText = when {
                    presentation.primaryText.isNotBlank() && presentation.primaryText != diffRendering ->
                        presentation.primaryText
                    isError && presentation.outputText.isNotBlank() && presentation.outputText != diffRendering ->
                        presentation.outputText
                    else -> null
                }
                if (preDiffText != null) {
                    CappedVerbatimSection(
                        text = preDiffText,
                        color = outputColor,
                        showAll = showAllLines,
                        onShowAll = { showAllLines = true },
                        wrap = isError,
                    )
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50))
                }
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    // ast_edit headings carry counts only ([+N/−M]); the
                    // word "Changes" belongs to the edit family heading.
                    text = if (toolName.equals("ast_edit", ignoreCase = true)) {
                        formatDiffStatsSuffix(diffStatsOf(diffLines)).trim()
                    } else {
                        stringResource(R.string.tool_changes)
                    },
                    style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f),
                )
                IconButton(
                    onClick = { showDiffFullView = true },
                    modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                ) {
                    Icon(
                        imageVector = AragentIcons.AutoMirrored.Outlined.OpenInNew,
                        contentDescription = stringResource(R.string.diff_open_full_view),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                    )
                }
            }
            if (showDiffFullView) {
                val root = LocalWorkspaceRoot.current
                val dialogTitle = presentation.targetLine.ifBlank { presentation.collapsedInput }
                    .removePrefix("$ ").withoutWorkspaceRoot(root)
                val lineNumbers = remember(diffLines) { diffLineNumbers(diffLines) }
                FullScreenDialog(
                    title = dialogTitle,
                    closeDescription = stringResource(R.string.diff_close),
                    onDismiss = { showDiffFullView = false },
                    subtitle = formatDiffStatsSuffix(diffStatsOf(diffLines)).trim(),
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
                            DiffLinesView(lines = diffLines, foldContext = false, softWrap = true, lineNumbers = lineNumbers)
                        } else {
                            Box(modifier = Modifier.horizontalScroll(rememberScrollState())) {
                                DiffLinesView(lines = diffLines, foldContext = false, softWrap = false, lineNumbers = lineNumbers)
                            }
                        }
                    }
                }
            }
            Box(modifier = Modifier.horizontalScroll(rememberScrollState())) {
                DiffLinesView(
                    lines = if (showAllDiff || diffLines.size <= EXPANDED_LINE_CAP) diffLines else diffLines.take(EXPANDED_LINE_CAP),
                    foldContext = !toolRunning,
                    gapExpanded = diffGapExpanded,
                    onGapExpanded = { index ->
                        diffGapExpanded = diffGapExpanded +
                            (index to ((diffGapExpanded[index] ?: 0) + DIFF_GAP_EXPAND_STEP))
                    },
                    softWrap = false,
                )
            }
            if (!showAllDiff && diffLines.size > EXPANDED_LINE_CAP) {
                ShowAllLinesRow(total = diffLines.size) { showAllDiff = true }
            }
            if (isError && !isEditFamily) {
                val diffRendering = diffLines.joinToString("\n") { line ->
                    val num = line.number?.let { "$it|" } ?: ""
                    when (line.kind) {
                        DiffKind.Added -> "+$num${line.text}"
                        DiffKind.Removed -> "-$num${line.text}"
                        DiffKind.Context -> " $num${line.text}"
                    }
                }
                // Failed-edit primaryText is the diff rendering itself;
                // the error message lives in outputText — show whichever
                // of the two actually differs from the diff.
                val secondaryText = listOf(presentation.primaryText, presentation.outputText)
                    .firstOrNull { it.isNotBlank() && it != diffRendering }
                if (secondaryText != null) {
                    OutputDivider()
                    CappedVerbatimSection(
                        text = secondaryText,
                        color = outputColor,
                        showAll = showAllLines,
                        onShowAll = { showAllLines = true },
                        wrap = isError,
                    )
                }
            }
        } else if (presentation.grepGroups.isNotEmpty()) {
            if (showPayload) {
                OutputDivider()
            }
            GrepGroupsView(
                groups = presentation.grepGroups,
                trailer = presentation.grepTrailer,
                query = presentation.grepQuery,
                color = outputColor,
                showAll = showAllLines,
            )
            val totalMatches = presentation.grepGroups.sumOf { it.matches.size }
            if (!showAllLines && totalMatches > EXPANDED_LINE_CAP) {
                ShowAllLinesRow(total = totalMatches) { showAllLines = true }
            }
        } else if (toolName.equals("read", ignoreCase = true) && !isError && presentation.readBodyLine.isNotBlank()) {
            if (showPayload) {
                OutputDivider()
            }
            ReadBodyView(presentation = presentation, toolId = toolId, color = outputColor)
        } else if (presentation.primaryText.isNotEmpty()) {
            if (showPayload) {
                OutputDivider()
            }
            if (toolName.equals("todo", ignoreCase = true)) {
                TodoBodyView(
                    presentation = presentation,
                    color = outputColor,
                    showAll = showAllLines,
                    onShowAll = { showAllLines = true },
                )
            } else {
                CappedVerbatimSection(
                    text = presentation.primaryText,
                    color = outputColor,
                    showAll = showAllLines,
                    onShowAll = { showAllLines = true },
                    keepTail = isShell,
                    wrap = isError,
                )
            }
        }
        ToolResultImages(presentation.images)
        if (truncated) {
            Text(
                text = stringResource(R.string.tool_output_truncated),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(vertical = LocalAragentSpacingTokens.current.xs),
            )
        }
    }
}

/** Read expanded body: one `<path>:<start>-<end>` line (workspace root
 *  stripped, wrapping) with a view button opening the full content in a
 *  full-screen dialog. Nothing renders when no path resolves. */
@Composable
private fun ReadBodyView(
    presentation: ToolPresentation,
    toolId: String?,
    color: Color,
) {
    val line = presentation.readBodyLine
    if (line.isBlank()) return
    var showFull by rememberSaveable(toolId) { mutableStateOf(false) }
    val display = line.withoutWorkspaceRoot(LocalWorkspaceRoot.current)
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = display,
            style = AragentMono.label,
            color = color,
            softWrap = true,
            modifier = Modifier.weight(1f),
        )
        IconButton(
            onClick = { showFull = true },
            modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
        ) {
            Icon(
                imageVector = AragentIcons.AutoMirrored.Outlined.OpenInNew,
                contentDescription = stringResource(R.string.view_file),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
            )
        }
    }
    if (showFull) {
        FullScreenDialog(
            title = display,
            closeDescription = stringResource(R.string.read_close),
            onDismiss = { showFull = false },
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
    showAll: Boolean,
    onShowAll: () -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    val dimmedColor = MaterialTheme.colorScheme.onSurfaceVariant
    val successColor = LocalStatusColors.current.success
    val allLines = remember(presentation.primaryText) { splitVerbatimLines(withoutTodoRemainingItemsSection(presentation.primaryText)) }
    val visibleLines = visibleVerbatimLines(allLines, showAll, keepTail = false, cap = EXPANDED_LINE_CAP)
    Column(modifier = Modifier.fillMaxWidth()) {
        presentation.todoCounts?.let { counts ->
            Row(
                modifier = Modifier.fillMaxWidth().padding(bottom = spacing.xs),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(spacing.md),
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
            val rootPrefix = LocalWorkspaceRoot.current.trimEnd('/')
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
                    text = todoDisplayLine(line).let { if (rootPrefix.isBlank()) it else it.replace("$rootPrefix/", "") }.ifEmpty { " " },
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
    if (!showAll && allLines.size > EXPANDED_LINE_CAP) {
        ShowAllLinesRow(total = allLines.size) { onShowAll() }
    }
}

/** Verbatim text capped at [EXPANDED_LINE_CAP] lines unless [showAll],
 *  with the shared ShowAll disclosure (used for payload, primary body,
 *  and the failed-edit secondary text). [keepTail] shows the last lines
 *  instead of the first (shell output). */
@Composable
private fun CappedVerbatimSection(
    text: String,
    color: Color,
    showAll: Boolean,
    onShowAll: () -> Unit,
    keepTail: Boolean = false,
    wrap: Boolean = false,
    fontStyle: FontStyle = FontStyle.Normal,
    modifier: Modifier = Modifier,
    colorForLine: ((String) -> Color)? = null,
    decorationForLine: ((String) -> TextDecoration)? = null,
    markdown: Boolean = false,
) {
    val allLines = remember(text) { splitVerbatimLines(text) }
    val visibleText = visibleVerbatimLines(allLines, showAll, keepTail, EXPANDED_LINE_CAP).joinToString("\n")
    if (markdown) {
        // Args render as markdown (user QA; ask tool opts out at call
        // sites). fontStyle/color params are verbatim-only.
        MarkdownText(text = visibleText, modifier = modifier.fillMaxWidth())
    } else {
        VerbatimSection(text = visibleText, color = color, modifier = modifier.fillMaxWidth(), wrap = wrap, fontStyle = fontStyle, colorForLine = colorForLine, decorationForLine = decorationForLine)
    }
    if (!showAll && allLines.size > EXPANDED_LINE_CAP) {
        ShowAllLinesRow(total = allLines.size) { onShowAll() }
    }
}

/** Expanded lines shown before the "Show all N lines" disclosure. */
private const val EXPANDED_LINE_CAP = 40

/** Disclosure row revealing all lines past [EXPANDED_LINE_CAP]; full
 *  touch-target height, chevron + count label. */
@Composable
private fun ShowAllLinesRow(total: Int, onClick: () -> Unit) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
            .clickable { onClick() },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
    ) {
        Icon(
            imageVector = AragentIcons.Outlined.ExpandMore,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
        )
        Text(
            text = stringResource(R.string.tool_show_all_lines, total),
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** Grep expanded body: per-file header with match count, matches under
 *  it with the literal query substring highlighted, capped at
 *  [EXPANDED_LINE_CAP] match lines unless [showAll]; trailer lines
 *  (notices) render verbatim after the groups. */
@Composable
private fun GrepGroupsView(
    groups: List<GrepFileGroup>,
    trailer: List<String>,
    query: String?,
    color: Color,
    showAll: Boolean,
) {
    // Inline span has no left wall: warning text on a neutral shade.
    val highlightStyle = SpanStyle(
        background = MaterialTheme.colorScheme.surfaceContainerHigh,
        color = LocalStatusColors.current.warning,
    )
    var renderedMatches = 0
    Column(modifier = Modifier.fillMaxWidth()) {
        groups.forEach { group ->
            Text(
                text = "${group.file} (${group.matches.size})",
                style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                color = MaterialTheme.colorScheme.onSurface,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.fillMaxWidth(),
            )
            group.matches.forEach { match ->
                if (!showAll && renderedMatches >= EXPANDED_LINE_CAP) return@forEach
                renderedMatches++
                val lineText = "${match.lineNo}${match.marker} ${match.text}"
                val annotated = remember(lineText, query) {
                    buildAnnotatedString {
                        append(lineText)
                        highlightRanges(match.text, query).forEach { range ->
                            val offset = lineText.length - match.text.length
                            addStyle(highlightStyle, offset + range.first, offset + range.last + 1)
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
            Text(
                text = line,
                style = AragentMono.label,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                softWrap = true,
                modifier = Modifier.fillMaxWidth(),
            )
        }
    }
}

/** Todo status glyph (user QA): hollow square = pending, square+check
 *  = in-progress (neutral check), GREEN square+check = completed.
 *  Blocked keeps the error `!` in a square frame via CheckBoxOutline
 *  tinted error; abandoned dims the outline. Single source for the
 *  todo floating bar and the todo tool-card body. */
@Composable
fun TodoStatusIcon(status: String, modifier: Modifier = Modifier) {
    val colors = MaterialTheme.colorScheme
    val (icon, tint) = when (status) {
        "completed" -> AragentIcons.Outlined.CheckBoxChecked to LocalStatusColors.current.success
        "in_progress" -> AragentIcons.Outlined.CheckBoxChecked to colors.onSurface
        "blocked" -> AragentIcons.Outlined.CheckBoxOutline to colors.error
        "abandoned" -> AragentIcons.Outlined.CheckBoxOutline to colors.onSurfaceVariant.copy(alpha = 0.6f)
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
    val root = ToolJsonParser(detailsJson).parse() as? JsonValue.Obj ?: return emptyList()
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

@Composable
private fun VerbatimSection(
    text: String,
    color: Color,
    modifier: Modifier = Modifier,
    wrap: Boolean = false,
    fontStyle: FontStyle = FontStyle.Normal,
    colorForLine: ((String) -> Color)? = null,
    decorationForLine: ((String) -> TextDecoration)? = null,
) {
    Box(modifier = modifier) {
        if (text.isNotEmpty()) {
            val rootPrefix = LocalWorkspaceRoot.current.trimEnd('/')
            val lines = remember(text, rootPrefix) {
                splitVerbatimLines(text).map { line ->
                    if (rootPrefix.isBlank()) line else line.replace("$rootPrefix/", "")
                }
            }
            if (wrap) {
                Column {
                    lines.forEach { line ->
                        Text(
                            text = line.ifEmpty { " " },
                            style = AragentMono.label.copy(
                                fontStyle = fontStyle,
                                textDecoration = decorationForLine?.invoke(line) ?: TextDecoration.None,
                            ),
                            color = colorForLine?.invoke(line) ?: color,
                            softWrap = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
            } else {
                val scrollState = rememberScrollState()
                Box(modifier = Modifier.fillMaxWidth().horizontalScroll(scrollState)) {
                    Column {
                        lines.forEach { line ->
                            Text(
                                text = line.ifEmpty { " " },
                                style = AragentMono.label.copy(
                                    fontStyle = fontStyle,
                                    textDecoration = decorationForLine?.invoke(line) ?: TextDecoration.None,
                                ),
                                color = colorForLine?.invoke(line) ?: color,
                                softWrap = false,
                            )
                        }
                    }
                }
            }
        }
    }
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
    val numbered = lines.any { it.number != null } || lineNumbers?.any { it != null } == true
    // Callers (expanded preview) may hoist gap state; otherwise keep it
    // here keyed by the diff lines (approval preview).
    val internalGaps = remember(lines) { mutableStateMapOf<Int, Int>() }
    val effectiveGaps: Map<Int, Int> = if (onGapExpanded != null) gapExpanded else internalGaps
    val gapSnapshot = effectiveGaps.toMap()
    val rows = remember(lines, foldContext, gapSnapshot) {
        if (foldContext) diffDisplayRows(lines, gapSnapshot) else lines.map { DiffDisplayRow.Line(it) }
    }
    val expandGap: (Int) -> Unit = { index ->
        if (onGapExpanded != null) {
            onGapExpanded(index)
        } else {
            internalGaps[index] = (internalGaps[index] ?: 0) + DIFF_GAP_EXPAND_STEP
        }
    }
    Column(modifier = if (softWrap) modifier.fillMaxWidth() else modifier) {
        rows.forEachIndexed { rowIndex, row ->
            when (row) {
                is DiffDisplayRow.Gap -> {
                    Row(
                        // Conditional fill like Line rows: inside the
                        // inline diff's horizontal-scroll box an
                        // unconditional fillMaxWidth would measure
                        // against infinite width.
                        modifier = Modifier
                            .then(if (softWrap) Modifier.fillMaxWidth() else Modifier)
                            .heightIn(min = 48.dp)
                            .padding(horizontal = LocalAragentSpacingTokens.current.sm)
                            .clickable { expandGap(row.gapIndex) },
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = "hidden: ${row.hidden}",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                is DiffDisplayRow.Line -> {
                    val line = row.line
                    val displayNumber = lineNumbers?.getOrNull(rowIndex) ?: line.number
                    val gutter = if (isDiffHunkHeader(line)) {
                        ""
                    } else {
                        when (line.kind) {
                            DiffKind.Added -> "+"
                            DiffKind.Removed -> "-"
                            DiffKind.Context -> " "
                        } + (displayNumber?.let { "$it|" } ?: "")
                    }
                    val semanticColor = when (line.kind) {
                        DiffKind.Added -> statusColors.success
                        DiffKind.Removed -> MaterialTheme.colorScheme.error
                        DiffKind.Context -> MaterialTheme.colorScheme.onSurface
                    }
                    // No left stripe bars on diff lines (user QA):
                    // the +/- gutter sign carries the kind.
                    Row(
                        modifier = Modifier
                            .then(if (softWrap) Modifier.fillMaxWidth() else Modifier),
                            .padding(horizontal = LocalAragentSpacingTokens.current.sm)
                    ) {
                        Text(
                            text = gutter,
                            style = AragentMono.label,
                            color = semanticColor,
                            softWrap = false,
                            modifier = Modifier.width(if (numbered) 44.dp else 12.dp),
                        )
                        Text(
                            text = line.text.ifEmpty { " " },
                            style = AragentMono.label,
                            color = MaterialTheme.colorScheme.onSurface,
                            softWrap = softWrap,
                            modifier = if (softWrap) Modifier.weight(1f) else Modifier,
                        )
                    }
                }
            }
        }
    }
}

/** Diff-first preview body for a pending tool call (approval card):
 *  synthesized diff when the args describe an edit, else the raw args
 *  in a bounded scroll box under an Arguments label with copy action. */
@Composable
fun ApprovalArgsPreview(
    toolName: String,
    args: String,
    label: String,
    copyDescription: String,
    modifier: Modifier = Modifier,
) {
    val lines = remember(toolName, args) {
        buildToolPresentation(
            ToolRun(id = "", name = toolName, args = args, running = false),
        ).diffLines
    }
    if (!lines.isNullOrEmpty()) {
        DiffLinesView(lines = lines, modifier = modifier)
    } else {
        Column(modifier = modifier) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f),
                )
                if (args.isNotEmpty()) {
                    AragentCopyButton(
                        text = args,
                        contentDescription = copyDescription,
                    )
                }
            }
            Surface(
                color = MaterialTheme.colorScheme.surfaceContainer,
                shape = MaterialTheme.shapes.small,
                modifier = Modifier.fillMaxWidth(),
            ) {
                SelectionContainer {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 96.dp)
                        .verticalScroll(rememberScrollState())
                        .padding(LocalAragentSpacingTokens.current.lg),
                ) {
                    // Args render as markdown (user QA); ask keeps the
                    // verbatim mono h-scroll preview.
                    if (toolName.equals("ask", ignoreCase = true)) {
                        Box(modifier = Modifier.horizontalScroll(rememberScrollState())) {
                            Text(
                                text = args,
                                style = AragentMono.body,
                                softWrap = false,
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


internal fun toolIconFor(name: String): ImageVector = when (name.lowercase()) {
    "bash", "shell" -> AragentIcons.Outlined.Terminal
    "read" -> AragentIcons.Outlined.Description
    "write", "edit", "apply_patch", "ast_edit" -> AragentIcons.Outlined.EditNote
    "todo" -> AragentIcons.Outlined.TodoChecklist
    "grep", "glob", "ast_grep", "web_search" -> Icons.Outlined.Search
    "eval" -> AragentIcons.Outlined.Code
    "ask" -> AragentIcons.AutoMirrored.Outlined.Chat
    else -> Icons.Outlined.Build
}
