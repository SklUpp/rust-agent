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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.layout.FlowRow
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
import androidx.compose.material.icons.outlined.Build
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.Icon
import androidx.compose.ui.graphics.vector.ImageVector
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
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.Dp
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.BlockRole
import dev.aragent.core.ui.BlockSlot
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
import dev.aragent.core.ui.normalizedFontWeight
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
 * Flat model everywhere: a plain column with no outer rounded card;
 * the expanded body is wrapped in a straight nested left rail
 * ([bodyRailColor], 2dp) with ~11dp start padding and no clip.
 * Per-tool differences are the slot lambdas and header params only —
 * no per-tool layouts.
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
    bodyRailColor: Color? = null,
    compactHeader: Boolean = false,
    onLongClick: (() -> Unit)? = null,
    headerIcon: ImageVector? = null,
    headerIconTint: Color = Color.Unspecified,
    titleItalic: Boolean = false,
    titleColor: Color = Color.Unspecified,
    headerExtra: @Composable RowScope.() -> Unit = {},
    headerExtraWeighted: Boolean = false,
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
                    fontWeight = titleFontWeight,
                    fontStyle = if (titleItalic) FontStyle.Italic else FontStyle.Normal,
                    color = resolvedTitleColor,
                ),
                softWrap = false,
                overflow = TextOverflow.Clip,
                maxLines = 1,
            )
            headerExtra()
            // Facts always after the target/command preview (e.g.
            // `Bash python3 … 163ms`): collapsed preview first, then
            // the fixed facts slot, then the chevron.
            if (!expanded && collapsedInput != null) {
                Box(modifier = Modifier.weight(1f)) {
                    collapsedInput.invoke()
                }
            } else if (!headerExtraWeighted) {
                Spacer(modifier = Modifier.weight(1f))
            }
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
                start = spacing.sm,
                end = spacing.sm,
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
                                start = if (bodyRailColor != null) 11.dp else spacing.sm,
                                end = spacing.sm,
                                bottom = if (bodyRailColor != null) spacing.sm else 0.dp,
                            ),
                    ) {
                        Column(verticalArrangement = Arrangement.spacedBy(spacing.dense)) {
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
        fadeColor = MaterialTheme.colorScheme.background,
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
 *  ask answers, …). The slot paints the visible tonal
 *  `surfaceContainerHigh` background by default (callers pass
 *  [containerFill] transparent explicitly). The viewer button
 *  draws top-end when the content overflows or [forceViewer] is set
 *  (read cards always offer the external-open control). */
@Composable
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
    content: @Composable () -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    val slotFill = containerFill ?: MaterialTheme.colorScheme.surfaceContainerHigh
    val fadeColor = if (slotFill == Color.Transparent) {
        MaterialTheme.colorScheme.background
    } else {
        slotFill
    }
    BlockSlot(
        role = BlockRole.Output,
        modifier = modifier.fillMaxWidth(),
        contentPadding = PaddingValues(horizontal = 10.dp, vertical = spacing.sm),
        containerFill = slotFill,
    ) {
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

/** Edit file-head row (prototype `.file-head`): start-truncated
 *  path left, diff stats right. No chevron of its own — the
 *  card header chevron is the only toggle. */
@Composable
internal fun EditPathRow(
    path: String,
    stats: DiffStats,
    modifier: Modifier = Modifier,
    staged: Boolean = false,
) {
    Row(
        modifier = modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
    ) {
        StartTruncatingPathText(path = path, modifier = Modifier.weight(1f))
        DiffStatsText(stats = stats, staged = staged)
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
    var showReadFull by rememberSaveable(tool.id + "-read") { mutableStateOf(false) }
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
            limitLabel = { count -> resources.getString(R.string.tool_header_limit, count) },
        )
    }
    val failed = tool.isError || presentation.detailsFailed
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
    val copyText = rememberClipboardCopy()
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
    val collapsedText = collapsedContainerText(canonicalToolName, presentation)
    val expandedText = expandedInputText(canonicalToolName, presentation)
    val hasGenericInput = !isRead && !isTodo && !isEditFamily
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
        syntax.value
    }
    val titleColor = when {
        statusKind == ToolStatusKind.Pending ->
            MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60)
        failed -> MaterialTheme.colorScheme.error
        // Italic titles (think, §1.5) stay muted.
        spec.titleItalic -> MaterialTheme.colorScheme.onSurfaceVariant
        else -> syntax.title
    }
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
    // Ask renders ONE read-only card: [ToolPresentation.primaryText]
    // already carries questions + hints + marked selected options +
    // the custom-answer line (see askCardText); the raw engine
    // output and the numbered answers are never rendered as
    // separate containers. Hint lines render muted.
    val askHintSet = remember(presentation.askHints) { presentation.askHints.toSet() }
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
        isAsk -> presentation.primaryText
        failed -> errorText
        presentation.grepGroups.isNotEmpty() -> grepFullText
        else -> presentation.primaryText.ifBlank { presentation.outputText }
    }
    val hasOutput = (when {
        isAsk -> presentation.primaryText.isNotBlank()
        failed -> errorText.isNotBlank()
        isWriteMulti -> presentation.writeFiles.any { it.content.isNotEmpty() }
        useMultiEdit -> presentation.editFiles.isNotEmpty() || preDiffText != null
        // Write cards never render a diff (plain content only,
        // incl. xd resolve applied paths / non-expandable).
        !isWriteCard && !presentation.diffLines.isNullOrEmpty() -> true
        presentation.grepGroups.isNotEmpty() -> true
        isRead -> readTargetLines.isNotEmpty() || readErrorLines.isNotEmpty()
        isSingleWrite -> writeContent != null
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
            staged = showsStagedDiffChip(presentation.isStaged, overallStats),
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
                    modifier = Modifier.weight(1f),
                )
            }
            if (writeLineCount > 0) {
                Text(
                    text = pluralStringResource(
                        R.plurals.tool_write_lines_count,
                        writeLineCount,
                        writeLineCount,
                    ),
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    softWrap = false,
                    overflow = TextOverflow.Clip,
                    maxLines = 1,
                )
            }
        }
    }
    val collapsedInputContent: (@Composable () -> Unit)? = when {
        isTodo || isRead || useMultiEdit -> null
        isWriteMulti || isSingleWrite -> null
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
        isWriteMulti -> ({
            Column(modifier = Modifier.fillMaxWidth()) {
                presentation.writeFiles.forEachIndexed { index, file ->
                    if (index > 0) {
                        HorizontalDivider(
                            color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha50),
                            thickness = 1.dp,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                    Column(
                        modifier = Modifier.fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
                    ) {
                        BlockSlot(role = BlockRole.Input) {
                            StartTruncatingPathText(path = file.path)
                        }
                        if (file.content.isNotEmpty()) {
                            OutputBlockSlot(
                                truncated = tool.truncated,
                                followTail = tool.running,
                                initialScrollToBottom = tool.running,
                                viewerContentDescription = viewerDescription,
                                onViewerClick = { writeFullContent = file.content },
                            ) {
                                Text(
                                    text = file.content,
                                    style = AragentMono.label,
                                    color = MaterialTheme.colorScheme.onSurface,
                                    softWrap = true,
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            }
                        }
                    }
                }
            }
        })
        isSingleWrite -> ({ singleWritePathRow(Modifier.fillMaxWidth()) })
        hasGenericInput && expandedText.isNotBlank() -> ({
            TextBlockBody(
                text = expandedText,
                color = MaterialTheme.colorScheme.onSurface,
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
                    OutputBlockSlot(truncated = tool.truncated,
                        viewerContentDescription = viewerDescription,
                        onViewerClick = { showOutputFull = true },
                    ) {
                        Text(
                            text = buildAnnotatedString {
                                presentation.primaryText.lines()
                                    .forEachIndexed { index, line ->
                                        if (index > 0) append("\n")
                                        if (line in askHintSet) {
                                            withStyle(SpanStyle(color = syntax.meta)) { append(line) }
                                        } else {
                                            append(line)
                                        }
                                    }
                            },
                            style = AragentMono.label,
                            color = MaterialTheme.colorScheme.onSurface,
                            softWrap = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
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
                                    staged = showsStagedDiffChip(presentation.isStaged, file.stats),
                                )
                            }
                            if (!fileLines.isNullOrEmpty()) {
                                OutputBlockSlot(truncated = tool.truncated,
                                    viewerContentDescription = viewerDescription,
                                    onViewerClick = { diffDialogPath = file.path },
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
                        OutputBlockSlot(truncated = tool.truncated) {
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
                    OutputBlockSlot(truncated = tool.truncated,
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
                    OutputBlockSlot(truncated = tool.truncated,
                        viewerContentDescription = viewerDescription,
                        onViewerClick = { showOutputFull = true },
                    ) {
                        Column(modifier = Modifier.fillMaxWidth()) {
                            GrepGroupsView(
                                groups = presentation.grepGroups,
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
                                    onOpen = { showOutputFull = true },
                                )
                            }
                        }
                    }
                }
                isRead -> {
                    OutputBlockSlot(truncated = tool.truncated,
                        forceViewer = true,
                        viewerContentDescription = viewerDescription,
                        onViewerClick = { showReadFull = true },
                    ) {
                        Column(modifier = Modifier.fillMaxWidth()) {
                            readTargetLines.forEach { line ->
                                Text(
                                    text = line,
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
                    OutputBlockSlot(truncated = tool.truncated,
                        viewerContentDescription = viewerDescription,
                        onViewerClick = { showOutputFull = true },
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
                    OutputBlockSlot(truncated = tool.truncated,
                        followTail = tool.running,
                        initialScrollToBottom = tool.running,
                        viewerContentDescription = viewerDescription,
                        onViewerClick = { writeFullContent = content },
                    ) {
                        Text(
                            text = content,
                            style = AragentMono.label,
                            color = MaterialTheme.colorScheme.onSurface,
                            softWrap = true,
                            modifier = Modifier.fillMaxWidth(),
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
                            color = MaterialTheme.colorScheme.onSurface,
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
            // Prototype rail chrome: transparent card, no outer
            // border; the straight nested body rail is neutral,
            // red on error (error border sits on the output slot).
            borderColor = MaterialTheme.colorScheme.outlineVariant,
            bordered = false,
            containerFill = null,
            bodyRailColor = if (failed) stripeColors.errorRail else stripeColors.rail,
            expanded = expanded,
            onToggle = {
                val next = !expanded
                expansionReporter?.invoke(tool.id, next)
                expanded = next
            },
            title = headerTitle,
            onLongClick = { menuExpanded = true },
            headerIcon = toolIconFor(canonicalToolName),
            headerIconTint = titleColor,
            titleItalic = spec.titleItalic,
            titleColor = titleColor,
            factsText = factsText,
            factsColor = syntax.meta,
            headerExtraWeighted = isWriteCard && !(isSingleWrite && expanded),
            headerExtra = {
                when {
                    isRead && readTargetLines.size == 1 -> {
                        StartTruncatingPathText(
                            path = readTargetLines.single(),
                            modifier = Modifier.weight(1f),
                        )
                    }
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
                    isSingleWrite -> {
                        if (!expanded) {
                            singleWritePathRow(Modifier.weight(1f))
                        }
                    }
                    isWriteMulti -> {
                        Row(
                            modifier = Modifier.weight(1f),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(spacing.sm),
                        ) {
                            Text(
                                text = pluralStringResource(
                                    R.plurals.tool_read_files_count,
                                    presentation.writeFiles.size,
                                    presentation.writeFiles.size,
                                ),
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                softWrap = false,
                                overflow = TextOverflow.Clip,
                                maxLines = 1,
                            )
                            if (writeLineCount > 0) {
                                Text(
                                    text = pluralStringResource(
                                        R.plurals.tool_write_lines_count,
                                        writeLineCount,
                                        writeLineCount,
                                    ),
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    softWrap = false,
                                    overflow = TextOverflow.Clip,
                                    maxLines = 1,
                                )
                            }
                        }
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
        writeFullContent?.let { content ->
            FullTextDialog(title = inputTitle, text = content, markdown = false) { writeFullContent = null }
        }
        if (showOutputFull && outputFullText.isNotBlank()) {
            FullTextDialog(title = outputTitle, text = outputFullText, markdown = false) { showOutputFull = false }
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
    val allLines = remember(presentation.primaryText) { splitVerbatimLines(withoutTodoRemainingItemsSection(presentation.primaryText)) }
    val visibleLines = visibleVerbatimLines(allLines, keepTail = true, cap = TOOL_INLINE_LINE_CAP)
    var showFull by remember(presentation.primaryText) { mutableStateOf(false) }
    Column(modifier = Modifier.fillMaxWidth()) {
        // Top counter: icons + numbers only, no status words.
        presentation.todoCounts?.let { counts ->
            FlowRow(
                modifier = Modifier.fillMaxWidth().padding(bottom = spacing.xs),
                horizontalArrangement = Arrangement.spacedBy(spacing.sm),
                verticalArrangement = Arrangement.spacedBy(spacing.xxs),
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
                        text = counts.active.toString(),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        softWrap = false,
                        maxLines = 1,
                        overflow = TextOverflow.Clip,
                    )
                }
                if (counts.blocked > 0) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(spacing.xxs),
                    ) {
                        TodoStatusIcon(status = "blocked")
                        Text(
                            text = counts.blocked.toString(),
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.error,
                            softWrap = false,
                            maxLines = 1,
                            overflow = TextOverflow.Clip,
                        )
                    }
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
                        text = counts.upcoming.toString(),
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
                        text = counts.done.toString(),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        softWrap = false,
                        maxLines = 1,
                        overflow = TextOverflow.Clip,
                    )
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
    val highlightStyle = SpanStyle(
        background = MaterialTheme.colorScheme.surfaceContainerHigh,
        color = LocalStatusColors.current.warning,
    )
    val semiBold = normalizedFontWeight(FontWeight.SemiBold, systemFontWeightAdjustment())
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
        groups.forEach { group ->
            if (renderedMatches >= TOOL_INLINE_MATCH_CAP) return@forEach
            if (!shouldHideGrepGroupHeader(groups.size, group.file, searchPath)) {
                Text(
                    text = "${group.file} (${group.matches.size})",
                    style = MaterialTheme.typography.labelLarge.copy(fontWeight = semiBold),
                    color = MaterialTheme.colorScheme.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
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
    val colors = MaterialTheme.colorScheme
    val (icon, tint) = when (status) {
        "completed" -> AragentIcons.Outlined.CheckBoxChecked to LocalStatusColors.current.success
        "in_progress" -> AragentIcons.Outlined.CheckBoxOutline to colors.onSurface
        "blocked" -> AragentIcons.Outlined.CheckBoxOutline to colors.error
        "abandoned" -> AragentIcons.Outlined.CheckBoxOutline to colors.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60)
        else -> AragentIcons.Outlined.CheckBoxOutline to colors.onSurfaceVariant.copy(alpha = AragentAlpha.alpha75)
    }
    val iconSize = LocalAragentDimensTokens.current.iconSm
    val bold = normalizedFontWeight(FontWeight.Bold, systemFontWeightAdjustment())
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
                fontWeight = bold,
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
    val gutterGap = 6.dp
    // Code column start (sign + gutter + gap); hunk headers and fold
    // gaps pad to it so everything aligns on one column.
    val codeColumnStart = signWidth + if (numbered) gutterWidth + gutterGap else 0.dp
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
    } else if (name.equals("git", ignoreCase = true)) {
        // Existing branch-shaped glyph for the read-only git tool.
        AragentIcons.Outlined.AccountTree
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
