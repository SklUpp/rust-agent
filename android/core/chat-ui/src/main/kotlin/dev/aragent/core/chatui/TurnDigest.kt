package dev.aragent.core.chatui

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.saveable.listSaver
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
import dev.aragent.core.ui.formatDuration
import dev.aragent.core.ui.LocalAragentStripeColors
import dev.aragent.core.ui.verticalStripeRail
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.systemFontWeightAdjustment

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

/** True only around the multi-tool body of a [TurnDigestRow]: children
 *  inside an actions list drop their external border and use the
 *  list-child fill. Single-tool fast paths stay standalone (false). */
internal val LocalInActionsList = compositionLocalOf { false }

/** Per-tool expansion reporter for cards inside a [TurnDigestRow]:
 *  the card reports `(toolId, expanded)` whenever its own expanded
 *  flag flips (see ToolExecutionCard), so the digest can remember
 *  which children were open before the run grew a second tool.
 *  Null outside a digest row. */
internal val LocalToolExpansionReporter =
    compositionLocalOf<((String, Boolean) -> Unit)?> { null }

/** Tool ids a digest knows were open before it (re)composed its
 *  children; a freshly composed card seeds its expanded state
 *  from this set, so the 1 -> 2+ transition reopens the first
 *  tool's body, not just the digest list. Empty outside a digest. */
internal val LocalForcedExpandedToolIds =
    compositionLocalOf<Set<String>> { emptySet() }

/** Initial digest expanded state: expanded iff any child tool was
 *  already open (pure; unit-tested). */
internal fun digestInitialExpanded(openChildIds: Set<String>): Boolean =
    openChildIds.isNotEmpty()

/** [openChildIds] after one child reports [open]; pure. */
internal fun openChildIdsAfter(
    current: Set<String>,
    toolId: String,
    open: Boolean,
): Set<String> = if (open) current + toolId else current - toolId

/** Expanded state after a child reports: opening a child always
 *  expands the digest; closing one never collapses it (manual
 *  digest toggles stay authoritative once the child set settles). */
internal fun digestExpandedAfterChildChange(
    currentExpanded: Boolean,
    openChildIds: Set<String>,
): Boolean = currentExpanded || openChildIds.isNotEmpty()

internal fun summarizeTurnDigest(
    tools: List<ToolRun>,
    durationMs: Long? = null,
    readFilesLabel: (Int) -> String = { count -> if (count == 1) "1 file" else "$count files" },
    grepMatchesLabel: (Int) -> String = { count -> if (count == 1) "1 match" else "$count matches" },
    grepSkippedLabel: (Int) -> String = { count -> "$count skipped" },
    factsLabels: DetailsFactsLabels = DetailsFactsLabels.Default,
    limitLabel: (Int) -> String = { count -> "lim $count" },
): TurnDigest = summarizeTurnDigestWithPresentations(
    tools = tools,
    durationMs = durationMs,
    readFilesLabel = readFilesLabel,
    grepMatchesLabel = grepMatchesLabel,
    grepSkippedLabel = grepSkippedLabel,
    factsLabels = factsLabels,
    limitLabel = limitLabel,
).digest

internal fun summarizeTurnDigestWithPresentations(
    tools: List<ToolRun>,
    durationMs: Long? = null,
    readFilesLabel: (Int) -> String = { count -> if (count == 1) "1 file" else "$count files" },
    grepMatchesLabel: (Int) -> String = { count -> if (count == 1) "1 match" else "$count matches" },
    grepSkippedLabel: (Int) -> String = { count -> "$count skipped" },
    customAnswerLabel: (String) -> String = { text -> "✓ Custom answer: $text" },
    factsLabels: DetailsFactsLabels = DetailsFactsLabels.Default,
    limitLabel: (Int) -> String = { count -> "lim $count" },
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
    var durationSumMs = 0L
    var hasToolDuration = false
    for (tool in tools) {
        val identity = toolIdentity(tool.name, parseToolArgs(tool.args))
        val name = identity.canonicalName
        val spec = ToolRendererRegistry.specFor(identity.canonicalName)
        val benignSkip = tool.isBenignSkip()
        // Details-derived failure counts exactly like shell/eval
        // facts do (see [detailsFailureOf]); benign skips stay
        // excluded from both buckets as before.
        val detailsFailed = toolDetailsFailed(tool)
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
                customAnswerLabel = customAnswerLabel,
                factsLabels = factsLabels,
                limitLabel = limitLabel,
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
                if ((tool.isError || detailsFailed) && !benignSkip) bashFail++ else if (!benignSkip) bashOk++
            }
        }
        if (spec.digestBucket == ToolDigestBucket.Eval) {
            if (!tool.running) {
                if ((tool.isError || detailsFailed) && !benignSkip) codeFail++ else if (!benignSkip) codeOk++
            }
        }
        val started = tool.startedAt
        val finished = tool.finishedAt
        if (started != null && finished != null && finished > started) {
            spanStart = spanStart?.let { minOf(it, started) } ?: started
            spanEnd = spanEnd?.let { maxOf(it, finished) } ?: finished
        }
        if (!tool.running) {
            tool.durationMs?.takeIf { it > 0L }?.let {
                hasToolDuration = true
                durationSumMs += it
            }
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
            if ((tool.isError || detailsFailed) && !benignSkip) {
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
            durationMs = durationMs?.takeIf { it > 0L } ?: spanMs
                ?: durationSumMs.takeIf { hasToolDuration && it > 0L },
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
    /** Single-child runs render the tool directly (no digest chrome
     *  double-wrap); multi-tool runs expand into flat cards. */
    toolCardsContent: @Composable (List<ToolRun>) -> Unit = {},
    modifier: Modifier = Modifier,
) {
    if (tools.isEmpty()) return
    // Child-expansion state is hoisted above the 1-vs-multi branch
    // so it survives the 1 -> 2+ transition: a first tool the user
    // opened while single must still be open (and the digest must
    // start expanded) once the second call arrives. Cards report
    // through [LocalToolExpansionReporter]; no animateContentSize
    // anywhere on this path (FoldVisibility owns the motion).
    var openChildIds by rememberSaveable(
        turnKey,
        stateSaver = listSaver<Set<String>, String>(save = { it.toList() }, restore = { it.toSet() }),
    ) { mutableStateOf(emptySet()) }
    val reportChildExpansion: (String, Boolean) -> Unit = { toolId, open ->
        openChildIds = openChildIdsAfter(openChildIds, toolId, open)
    }
    if (tools.size == 1) {
        // Tool #1 renders as its own plain card (stable identity with
        // the pre-digest era); the wrapper only appears at >=2 tools
        // INSIDE this composable, so no row type/key swap occurs —
        // LazyColumn still sees one TurnDigest row whose content
        // grows a header + siblings. Failed/cancelled single tools
        // carry their red contour on the card's own BlockStack
        // border — no stripe/square chrome here.
        CompositionLocalProvider(
            LocalToolExpansionReporter provides reportChildExpansion,
            LocalForcedExpandedToolIds provides openChildIds,
        ) {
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
    val customAnswerPrefix = stringResource(R.string.tool_ask_custom_answer)
    val factsLabels = rememberDetailsFactsLabels()
    val digestResult = remember(tools, resources, customAnswerPrefix, factsLabels) {
        summarizeTurnDigestWithPresentations(
            tools = tools,
            readFilesLabel = { count -> resources.getQuantityString(R.plurals.tool_read_files_count, count, count) },
            grepMatchesLabel = { count -> resources.getQuantityString(R.plurals.tool_grep_matches_count, count, count) },
            grepSkippedLabel = { count -> resources.getQuantityString(R.plurals.tool_grep_skipped_count, count, count) },
            customAnswerLabel = { text -> "$customAnswerPrefix $text" },
            factsLabels = factsLabels,
            limitLabel = { count -> resources.getString(R.string.tool_header_limit, count) },
        )
    }
    val digest = digestResult.digest
    val digestKind = remember(tools) { aggregateToolStatusKind(tools) }
    val digestSemiBold = normalizedFontWeight(
        FontWeight.SemiBold, systemFontWeightAdjustment(),
    )
    val digestNormal = normalizedFontWeight(
        FontWeight.Normal, systemFontWeightAdjustment(),
    )
    val execPillLabel = remember(tools) {
        if (digest.isRunning) null else aggregatePillLabel(tools)
    }
    var expanded by rememberSaveable(turnKey) { mutableStateOf(digestInitialExpanded(openChildIds)) }
    // A child opening inside the digest keeps/puts the list in the
    // expanded state; manual header collapse afterwards is not
    // overridden (the effect only reruns when the child set
    // changes, and only ever expands).
    LaunchedEffect(openChildIds) {
        if (digestExpandedAfterChildChange(expanded, openChildIds)) expanded = true
    }
    // Turn duration pill (footer turn-time stays textual): same pill
    // style, immediately after the execution-time pill. While running
    // the exec pill already ticks live, so the turn pill is suppressed.
    // On settled turns it renders unless its label duplicates the
    // aggregate exec pill (span covering the whole turn).
    val turnPillLabel = turnPillLabelOf(digest)
    // §1.5: the list itself carries no fill and no border — only the
    // 4dp blue stripe at its left edge (active while any tool in the
    // turn runs, i.e. [TurnDigest.isRunning]; idle once settled).
    // Per-tool failure contour lives on each card's BlockStack border.
    val stripeColors = LocalAragentStripeColors.current
    val stripeColor = if (digest.isRunning) stripeColors.listActive else stripeColors.listIdle
    // No animateContentSize on this container: the body is already a
    // FoldVisibility (expand/shrink), and a second size animation on
    // the same axis compounds into jerky/jumpy motion (user QA).
    // FoldVisibility is the single animation owner here.
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .verticalStripeRail(stripeColor)
            .padding(start = LocalAragentSpacingTokens.current.md, end = LocalAragentSpacingTokens.current.sm),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth(),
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
            // Status colors: failed rows red text only; running and
            // pending render normal/dim text — no warning/error fills.
            val digestNameColor = when (digestKind) {
                ToolStatusKind.Failed -> MaterialTheme.colorScheme.error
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
                            withStyle(SpanStyle(fontWeight = digestSemiBold, color = digestNameColor)) { append(boldPart) }
                            append(headerText.removePrefix(boldPart))
                        },
                        style = MaterialTheme.typography.labelMedium.copy(fontWeight = digestNormal),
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
            // §1.5: no digest-container fill — child tool cards sit
            // directly on the page surface inside the blue stripe;
            // their own slot fills/borders are owned by the card
            // template (ChatToolCards.kt), not by this list.
            CompositionLocalProvider(
                LocalToolPresentations provides digestResult.presentations,
                LocalInActionsList provides true,
                LocalToolExpansionReporter provides reportChildExpansion,
                LocalForcedExpandedToolIds provides openChildIds,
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
    }
}
