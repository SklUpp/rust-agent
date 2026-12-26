package dev.aragent.core.chatui

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.background
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.Row
import androidx.compose.ui.Alignment
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.unit.dp
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.ExpandableChevronVariant
import dev.aragent.core.ui.ExpandableSection
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.formatDuration
import dev.aragent.core.ui.LeftStripe

/**
 * Pure per-turn verb aggregation for the inline digest row. [durationMs]
 * is the caller-supplied turn duration (backend summary or wall clock)
 * when known; otherwise the sum of finished tool durations.
 */
@Immutable
internal data class TurnDigest(
    val toolCount: Int,
    val durationMs: Long?,
    val readCount: Int,
    val searchCount: Int,
    val changedFiles: List<String>,
    val studiedFiles: List<String> = emptyList(),
    val added: Int,
    val removed: Int,
    val bashSucceeded: Int,
    val bashFailed: Int,
    val codeSucceeded: Int,
    val codeFailed: Int,
    val errorsFixed: Int,
    /** Ids of failures later matched by a same-target success (the
     *  "errors fixed" category targets); empty when nothing fixed. */
    val fixedErrorIds: Set<String> = emptySet(),
    /** Live header state: true while any tool in the turn is running. */
    val isRunning: Boolean = false,
    /** Display name of the current (last running, else last) tool; ""
     *  for an empty turn. Drives the one-word running digest header. */
    val currentToolName: String = "",
)

/**
 * Digest header text from already-pluralized resource segments:
 * while running, the single current-tool display name ([TurnDigest.currentToolName]);
 * after completion, "N actions" plus the files-changed segment only when
 * [filesChangedLabel] is non-null (i.e. filesChanged > 0).
 */
internal fun turnDigestHeaderText(
    digest: TurnDigest,
    actionsLabel: String,
    filesChangedLabel: String?,
): String =
    if (digest.isRunning && digest.currentToolName.isNotBlank()) {
        digest.currentToolName
    } else {
        listOfNotNull(actionsLabel.takeIf { it.isNotBlank() }, filesChangedLabel)
            .joinToString(" | ")
    }

// Changed/read/grep/eval/shell classification and the failure-key
// source now live in ToolRendererRegistry (ToolSpec facets).

/** Digest plus the gated presentations it already built, keyed by tool
 *  id, so tool cards composed inside the digest reuse them instead of
 *  re-parsing args/details (the former double `buildToolPresentation`).
 *  Tools the digest gate skipped are absent; their cards build their
 *  own presentation as before. */
internal data class TurnDigestResult(
    val digest: TurnDigest,
    val presentations: Map<String, ToolPresentation>,
)

/** Presentations built by the digest for the cards inside it. The type
 *  is internal, so it travels via a composition local instead of the
 *  public `toolCardsContent` seam. Empty outside a digest. */
internal val LocalToolPresentations =
    compositionLocalOf<Map<String, ToolPresentation>> { emptyMap() }

internal fun summarizeTurnDigest(
    tools: List<ToolRun>,
    durationMs: Long? = null,
    readFilesLabel: (Int) -> String = { count -> if (count == 1) "1 file" else "$count files" },
    grepMatchesLabel: (Int) -> String = { count -> if (count == 1) "1 match" else "$count matches" },
    grepSkippedLabel: (Int) -> String = { count -> "$count skipped" },
): TurnDigest = summarizeTurnDigestWithPresentations(
    tools = tools,
    durationMs = durationMs,
    readFilesLabel = readFilesLabel,
    grepMatchesLabel = grepMatchesLabel,
    grepSkippedLabel = grepSkippedLabel,
).digest

internal fun summarizeTurnDigestWithPresentations(
    tools: List<ToolRun>,
    durationMs: Long? = null,
    readFilesLabel: (Int) -> String = { count -> if (count == 1) "1 file" else "$count files" },
    grepMatchesLabel: (Int) -> String = { count -> if (count == 1) "1 match" else "$count matches" },
    grepSkippedLabel: (Int) -> String = { count -> "$count skipped" },
): TurnDigestResult {
    var reads = 0
    var searches = 0
    val changedFiles = LinkedHashSet<String>()
    val studiedFiles = LinkedHashSet<String>()
    var added = 0
    var removed = 0
    var bashOk = 0
    var bashFail = 0
    var codeOk = 0
    var codeFail = 0
    var errorsFixed = 0
    val pendingFailureIds = HashMap<String, MutableList<String>>()
    val fixedErrorIds = LinkedHashSet<String>()
    val presentations = LinkedHashMap<String, ToolPresentation>()
    var spanStart: Long? = null
    var spanEnd: Long? = null
    for (tool in tools) {
        val name = tool.name.lowercase()
        val spec = ToolRendererRegistry.specFor(name)
        val benignSkip = tool.isBenignSkip()
        // Presentation is only consumed by changed/read/grep tools and
        // finished-tool failure matching; building it for every tool
        // (then again in ToolExecutionCard) doubles the parse cost.
        // Gated builds are kept for the matching card (see
        // [TurnDigestResult]); blank ids never key the map.
        val presentation = if (spec.needsPresentationForDigest(tool.running)) {
            buildToolPresentation(
                tool,
                readFilesLabel = readFilesLabel,
                grepMatchesLabel = grepMatchesLabel,
                grepSkippedLabel = grepSkippedLabel,
            )
        } else {
            null
        }
        if (presentation != null && tool.id.isNotEmpty()) {
            presentations[tool.id] = presentation
        }
        if (presentation != null && spec.digestBucket == ToolDigestBucket.Changed) {
            val stats = diffStatsOf(presentation.diffLines)
            added += stats.added
            removed += stats.removed
        }
        when (spec.digestBucket) {
            ToolDigestBucket.Read -> reads++
            ToolDigestBucket.Grep, ToolDigestBucket.SearchContext -> searches++
            else -> Unit
        }
        if (presentation != null && spec.digestBucket == ToolDigestBucket.Changed && presentation.collapsedInput.isNotBlank()) {
            changedFiles += presentation.collapsedInput
        }
        if (presentation != null && spec.digestBucket == ToolDigestBucket.Read) {
            val readPath = presentation.targetLine.ifBlank { presentation.collapsedInput }.trim()
            if (readPath.isNotEmpty()) studiedFiles += readPath
        }
        if (presentation != null && spec.digestBucket == ToolDigestBucket.Grep) {
            presentation.grepGroups.forEach { group ->
                val file = group.file.trim()
                if (file.isNotEmpty()) studiedFiles += file
            }
        }
        if (spec.digestBucket == ToolDigestBucket.Shell) {
            if (!tool.running) {
                if (tool.isError && !benignSkip) bashFail++ else if (!benignSkip) bashOk++
            }
        }
        if (spec.digestBucket == ToolDigestBucket.Eval) {
            if (!tool.running) {
                if (tool.isError && !benignSkip) codeFail++ else if (!benignSkip) codeOk++
            }
        }
        val started = tool.startedAt
        val finished = tool.finishedAt
        if (started != null && finished != null && finished > started) {
            spanStart = spanStart?.let { minOf(it, started) } ?: started
            spanEnd = spanEnd?.let { maxOf(it, finished) } ?: finished
        }
        if (!tool.running) {
            // A failure counts as fixed only when the SAME tool on the
            // SAME target later succeeds (an unrelated success after an
            // intentional probe failure is not a fix).
            val failureTarget = when (spec.failureTarget) {
                ToolFailureTarget.RawArgs -> tool.args
                ToolFailureTarget.Todo -> todoFailureTarget(tool)
                ToolFailureTarget.Collapsed -> presentation?.collapsedInput.orEmpty()
            }
            val failureKey = name + "|" + failureTarget
            if (tool.isError && !benignSkip) {
                pendingFailureIds.getOrPut(failureKey) { ArrayList() } += tool.id
            } else {
                val pending = pendingFailureIds[failureKey]
                if (!pending.isNullOrEmpty()) {
                    fixedErrorIds += pending.removeAt(pending.lastIndex)
                    errorsFixed++
                }
            }
        }
    }
    val spanMs = spanStart?.let { start -> spanEnd?.let { end -> (end - start).takeIf { it > 0L } } }
    return TurnDigestResult(
        digest = TurnDigest(
            toolCount = tools.size,
            durationMs = durationMs?.takeIf { it > 0L } ?: spanMs,
            readCount = reads,
            searchCount = searches,
            changedFiles = changedFiles.toList(),
            studiedFiles = studiedFiles.toList(),
            added = added,
            removed = removed,
            bashSucceeded = bashOk,
            bashFailed = bashFail,
            codeSucceeded = codeOk,
            codeFailed = codeFail,
            errorsFixed = errorsFixed,
            fixedErrorIds = LinkedHashSet(fixedErrorIds),
            isRunning = tools.any { it.running },
            currentToolName = (tools.lastOrNull { it.running } ?: tools.lastOrNull())
                ?.let { toolDisplayName(it.name) }.orEmpty(),
        ),
        presentations = presentations,
    )
}

/** Turn-duration pill label: null while running (the live exec pill
 *  ticks; a second ticking pill would flicker). On settled turns it
 *  renders ALWAYS next to the exec pill (user QA: turn time was
 *  missing on device even when the aggregate pill showed). */
internal fun turnPillLabelOf(digest: TurnDigest): String? =
    if (digest.isRunning) null else digest.durationMs?.let { formatDuration(it) }

/** A settled digest whose TURN ended cancelled/interrupted: driven by
 *  the turn outcome, not per-tool any-match (a steering-skipped tool
 *  mid-turn must not paint a completed digest red+square). */
internal fun digestIsCancelled(outcome: ChatTurnOutcome): Boolean =
    outcome == ChatTurnOutcome.Cancelled || outcome == ChatTurnOutcome.Interrupted

/** Aggregate time pill for the digest header. Settled turns render a
 *  static label (the ticker is never read); while any tool runs,
 *  subscribes to [LocalTickerMs] in this leaf via [derivedStateOf]
 *  so only the pill recomposes per tick. */
@Composable
internal fun DigestTimePill(tools: List<ToolRun>, modifier: Modifier = Modifier) {
    if (!aggregateElapsedTickEnabled(tools)) {
        aggregatePillLabel(tools)?.let { TimePill(label = it, modifier = modifier) }
        return
    }
    val nowState = rememberTickerNowMsState()
    val label by remember(tools, nowState) {
        derivedStateOf { aggregatePillLabel(tools, nowState.value) }
    }
    label?.let { TimePill(label = it, modifier = modifier) }
}

/**
 * Inline expandable digest at the end of a completed turn: the summary
 * row toggles the turn's tool cards, each tool as its own flat single
 * card — no grouping and no nested per-tool rows inside the digest.
 * State is saveable per turn.
 */
@Composable
fun TurnDigestRow(
    turnKey: String,
    tools: List<ToolRun>,
    /** Turn outcome from the backend summary; drives the cancelled
     *  indicator. Defaults Completed (live/running rows). */
    outcome: ChatTurnOutcome = ChatTurnOutcome.Completed,
    /** Single-child runs render the tool directly (no digest chrome
     *  double-wrap); multi-tool runs expand into flat cards. */
    toolCardsContent: @Composable (List<ToolRun>) -> Unit = {},
    modifier: Modifier = Modifier,
) {
    if (tools.isEmpty()) return
    // Hoisted theme read for the cancelled-state LeftStripe overlays.
    val stripeColor = MaterialTheme.colorScheme.error
    if (tools.size == 1) {
        // Tool #1 renders as its own plain card (stable identity with
        // the pre-digest era); the wrapper only appears at >=2 tools
        // INSIDE this composable, so no row type/key swap occurs —
        // LazyColumn still sees one TurnDigest row whose content
        // grows a header + siblings. Cancelled single tools get the
        // same square + 3dp stripe chrome as the multi path (only
        // while cancelled; settled non-cancelled stays plain).
        val singleCancelled = !tools.first().running && digestIsCancelled(outcome)
        if (singleCancelled) {
            // Cancelled chrome: square-clipped surface + flush 3dp
            // stripe overlay; the intrinsic outer Box bounds the
            // stripe height and content keeps its horizontal inset.
            Box(
                modifier = modifier
                    .fillMaxWidth()
                    .height(IntrinsicSize.Max)
                    .clip(RoundedCornerShape(0.dp))
                    .background(MaterialTheme.colorScheme.surfaceContainerLow),
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = LocalAragentSpacingTokens.current.sm),
                ) {
                    toolCardsContent(tools)
                }
                LeftStripe(
                    color = stripeColor,
                    verticalInset = 0.dp,
                    rounded = false,
                    modifier = Modifier.align(Alignment.CenterStart),
                )
            }
        } else {
            Box(modifier = modifier.fillMaxWidth()) {
                toolCardsContent(tools)
            }
        }
        return
    }
    // Same localized labels the cards build with, so a reused digest
    // presentation renders the identical header. Resources join the
    // keys so a locale change rebuilds instead of serving stale plurals.
    val resources = LocalContext.current.resources
    val digestResult = remember(tools, resources) {
        summarizeTurnDigestWithPresentations(
            tools = tools,
            readFilesLabel = { count -> resources.getQuantityString(R.plurals.tool_read_files_count, count, count) },
            grepMatchesLabel = { count -> resources.getQuantityString(R.plurals.tool_grep_matches_count, count, count) },
            grepSkippedLabel = { count -> resources.getQuantityString(R.plurals.tool_grep_skipped_count, count, count) },
        )
    }
    val digest = digestResult.digest
    val digestKind = remember(tools) { aggregateToolStatusKind(tools) }
    val execPillLabel = remember(tools) {
        if (digest.isRunning) null else aggregatePillLabel(tools)
    }
    var expanded by rememberSaveable(turnKey) { mutableStateOf(false) }
    // Turn duration pill (footer turn-time stays textual): same pill
    // style, immediately after the execution-time pill. While running
    // the exec pill already ticks live, so the turn pill is suppressed.
    // On settled turns it renders unless its label duplicates the
    // aggregate exec pill (span covering the whole turn).
    val turnPillLabel = turnPillLabelOf(digest)
    // Cancelled turn: red 3dp left indicator + square corners while
    // the indicator is active; plain rounded card otherwise.
    val cancelled = !digest.isRunning && digestIsCancelled(outcome)
    // No animateContentSize on this container: the body is already a
    // FoldVisibility (expand/shrink), and a second size animation on
    // the same axis compounds into jerky/jumpy motion (user QA).
    // FoldVisibility is the single animation owner here.
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .then(if (cancelled) Modifier.height(IntrinsicSize.Max) else Modifier),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clip(if (cancelled) RoundedCornerShape(0.dp) else MaterialTheme.shapes.small)
                .background(MaterialTheme.colorScheme.surfaceContainerLow)
                .padding(horizontal = LocalAragentSpacingTokens.current.sm),
    ) {
        val expandStateDescription = stringResource(if (expanded) R.string.tool_collapse_details else R.string.tool_expand_details)
        ExpandableSection(
            expanded = expanded,
            onToggle = { expanded = !expanded },
            modifier = Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(topStart = 14.dp, topEnd = 14.dp)),
            chevronVariant = ExpandableChevronVariant.Hidden,
            stateDescription = expandStateDescription,
            contentPadding = PaddingValues(horizontal = LocalAragentSpacingTokens.current.sm),
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
        ) {
            if (!digest.isRunning) {
                Icon(
                    imageVector = AragentIcons.Outlined.Checklist,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                )
            }
            val headerText = turnDigestHeaderText(
                digest = digest,
                actionsLabel = if (digest.isRunning) {
                    ""
                } else {
                    pluralStringResource(R.plurals.turn_digest_actions_count, digest.toolCount, digest.toolCount)
                },
                filesChangedLabel = if (digest.isRunning || digest.changedFiles.isEmpty()) {
                    null
                } else {
                    pluralStringResource(R.plurals.turn_digest_files_changed, digest.changedFiles.size, digest.changedFiles.size)
                },
            )
            val digestNameColor = when (digestKind) {
                ToolStatusKind.Failed -> MaterialTheme.colorScheme.error
                ToolStatusKind.Running -> LocalStatusColors.current.warning
                ToolStatusKind.Pending ->
                    MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60)
                else -> MaterialTheme.colorScheme.onSurfaceVariant
            }
            // Single weighted Box owns the flexible width: inside it the
            // text caps at the box width (weight fill=false) with the
            // chevron right after intrinsic text; pills after the box
            // always reach the far edge (review P1: Text+Spacer as two
            // weighted siblings split the remainder and starved both).
            Box(modifier = Modifier.weight(1f)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                ) {
                    Text(
                        text = buildAnnotatedString {
                            val boldPart = if (digest.isRunning) headerText else headerText.substringBefore(" | ")
                            withStyle(SpanStyle(fontWeight = FontWeight.SemiBold, color = digestNameColor)) { append(boldPart) }
                            append(headerText.removePrefix(boldPart))
                        },
                        style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Normal),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.weight(1f, fill = false),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (expanded) {
                        ChevronGlyph(expanded = expanded)
                    }
                }
            }
            DigestTimePill(tools)
            // Turn pill on settled turns, suppressed when identical
            // to the aggregate exec pill above (duplicate pills for
            // one span read as a rendering bug).
            if (turnPillLabel != null && turnPillLabel != execPillLabel) {
                TimePill(label = turnPillLabel)
            }
        }
        FoldVisibility(visible = expanded) {
            // Hierarchy ladder, one neutral step apart each (user QA:
            // nested elements must read clearly, never bright):
            // background #000 < digest container Low #06 < tool cards
            // Container #10 < raised surfaces #1A < highest #24. The
            // inner group Box carries NO fill of its own — cards sit
            // directly on the digest tone, one step up.
            CompositionLocalProvider(
                LocalToolPresentations provides digestResult.presentations,
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(top = LocalAragentSpacingTokens.current.sm, bottom = LocalAragentSpacingTokens.current.sm)
                        .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.md),
                ) {
                    Column(
                        modifier = Modifier.fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.md),
                    ) {
                        tools.forEach { tool ->
                            toolCardsContent(listOf(tool))
                        }
                    }
                }
            }
        }
        }
        if (cancelled) {
            LeftStripe(
                color = stripeColor,
                verticalInset = 0.dp,
                rounded = false,
                modifier = Modifier.align(Alignment.CenterStart),
            )
        }
    }
}
