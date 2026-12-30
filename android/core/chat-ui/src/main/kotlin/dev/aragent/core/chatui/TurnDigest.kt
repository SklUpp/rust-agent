package dev.aragent.core.chatui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.LayoutDirection
import dev.aragent.core.ui.LocalAragentDimensTokens
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.unit.dp
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.remember
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.formatDuration
import dev.aragent.core.ui.LocalAragentStripeColors
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.rememberStripePulse
import dev.aragent.core.ui.systemFontWeightAdjustment

/** Width of the shared semantic-group vertical guide (digest group +
 *  thought rail): one guide axis for every nested row. */
internal val CHAT_GUIDE_WIDTH = 1.5.dp

/**
 * Pure per-turn verb aggregation for the inline digest row. [durationMs]
 * is the caller-supplied turn duration when known (> 0); otherwise the
 * sum of settled tools' explicit durations — never a timestamp span.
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
    /** Total shell/eval calls (semantic summary bucket). */
    val commandCount: Int = 0,
    /** Total edit/write calls (semantic summary bucket); [changedFiles]
     *  is used for the file count when it parsed at least one path. */
    val changedCallCount: Int = 0,
    /** Calls outside the primary semantic buckets (todo/ask/web/…). */
    val otherCount: Int = 0,
)

/** Semantic call-type buckets shown in the digest header. */
internal enum class DigestSummaryKind { Commands, Reads, Changes, Searches, Other }

@Immutable
internal data class DigestSummaryEntry(
    val kind: DigestSummaryKind,
    val count: Int,
    /** Tool invocations behind [count]; differs only for Changes, where
     *  [count] is distinct files but overflow must count hidden calls. */
    val callCount: Int = count,
)

@Immutable
internal data class DigestSummarySelection(
    val visible: List<DigestSummaryEntry>,
    val overflow: Int,
)

/** At most this many call-type categories fit the header line; the rest
 *  collapse into a compact "+K" overflow count. */
internal const val DIGEST_SUMMARY_MAX_CATEGORIES = 2

/** Semantic summary breakdown in fixed priority order with zero buckets
 *  dropped. Pure so the header computation stays unit-testable. */
internal fun digestSummaryEntries(digest: TurnDigest): List<DigestSummaryEntry> {
    val entries = ArrayList<DigestSummaryEntry>()
    if (digest.commandCount > 0) {
        entries += DigestSummaryEntry(DigestSummaryKind.Commands, digest.commandCount)
    }
    if (digest.readCount > 0) {
        entries += DigestSummaryEntry(DigestSummaryKind.Reads, digest.readCount)
    }
    val changed = if (digest.changedFiles.isNotEmpty()) {
        digest.changedFiles.size
    } else {
        digest.changedCallCount
    }
    if (changed > 0) {
        entries += DigestSummaryEntry(
            DigestSummaryKind.Changes,
            changed,
            callCount = digest.changedCallCount.takeIf { it > 0 } ?: changed,
        )
    }
    if (digest.searchCount > 0) {
        entries += DigestSummaryEntry(DigestSummaryKind.Searches, digest.searchCount)
    }
    if (digest.otherCount > 0) {
        entries += DigestSummaryEntry(DigestSummaryKind.Other, digest.otherCount)
    }
    return entries
}

/** First [maxCategories] semantic categories plus the hidden-call
 *  overflow: the badge counts calls the collapsed header hides, not
 *  hidden categories, so "+K" matches what expansion reveals. */
internal fun selectDigestSummary(
    entries: List<DigestSummaryEntry>,
    maxCategories: Int = DIGEST_SUMMARY_MAX_CATEGORIES,
): DigestSummarySelection {
    val visible = entries.take(maxCategories)
    val overflow = entries.drop(visible.size).sumOf { it.callCount }
    return DigestSummarySelection(visible = visible, overflow = overflow)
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

/** True only around a [DigestToolRow]: children inside an actions
 *  list drop their external border and use the list-child fill. */
internal val LocalInActionsList = compositionLocalOf { false }

/** Per-tool expansion reporter for cards inside a [DigestToolRow]:
 *  the card reports `(toolId, expanded)` whenever its own expanded
 *  flag flips (see ToolExecutionCard), so the caller can remember
 *  which children were open before the run grew a second tool.
 *  Null outside a digest row. */
internal val LocalToolExpansionReporter =
    compositionLocalOf<((String, Boolean) -> Unit)?> { null }

/** Opens a persisted subagent child session from a task card
 *  (`(childId, roleLabel)`); provided by the host app around the
 *  chat feed. Null outside a host that supports drill-in. */
val LocalOpenChildSession =
    compositionLocalOf<((String, String) -> Unit)?> { null }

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
    grepSkippedLabel: (Int) -> String = { count -> "$count skipped" },
    factsLabels: DetailsFactsLabels = DetailsFactsLabels.Default,
): TurnDigest = summarizeTurnDigestWithPresentations(
    tools = tools,
    durationMs = durationMs,
    grepSkippedLabel = grepSkippedLabel,
    factsLabels = factsLabels,
).digest

internal fun summarizeTurnDigestWithPresentations(
    tools: List<ToolRun>,
    durationMs: Long? = null,
    grepSkippedLabel: (Int) -> String = { count -> "$count skipped" },
    customAnswerLabel: (String) -> String = { text -> "✓ Custom answer: $text" },
    factsLabels: DetailsFactsLabels = DetailsFactsLabels.Default,
): TurnDigestResult {
    var reads = 0
    var searches = 0
    var commandCalls = 0
    var changedCalls = 0
    var otherCalls = 0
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
    var durationSumMs = 0L
    var hasToolDuration = false
    for (tool in tools) {
        val identity = toolIdentity(tool.name, parseToolArgs(tool.args))
        val name = identity.canonicalName
        val spec = ToolRendererRegistry.specFor(identity.canonicalName)
        val benignSkip = tool.isBenignSkip()
        val denied = tool.isDenied()
        // Details-derived failure counts exactly like shell/eval
        // facts do (see [detailsFailureOf]); benign skips and policy
        // denials stay excluded from both buckets.
        val detailsFailed = toolDetailsFailed(tool)
        // Presentation is only consumed by changed/read/grep tools and
        // finished-tool failure matching; building it for every tool
        // (then again in ToolExecutionCard) doubles the parse cost.
        // Gated builds are kept for the matching card (see
        // [TurnDigestResult]); blank ids never key the map.
        var settledTool = !tool.running
        if (benignSkip || denied) settledTool = false
        val presentation = if (spec.needsPresentationForDigest(tool.running)) {
            buildToolPresentation(
                tool,
                grepSkippedLabel = grepSkippedLabel,
                customAnswerLabel = customAnswerLabel,
                factsLabels = factsLabels,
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
            ToolDigestBucket.Shell, ToolDigestBucket.Eval -> commandCalls++
            ToolDigestBucket.Changed -> changedCalls++
            ToolDigestBucket.None -> otherCalls++
        }
        val changedInput = presentation?.collapsedInput?.takeIf { it.isNotBlank() }
        if (spec.digestBucket == ToolDigestBucket.Changed && changedInput != null) {
            changedFiles += changedInput
        }
        val readPath = if (spec.digestBucket == ToolDigestBucket.Read && presentation != null) {
            presentation.targetLine.ifBlank { presentation.collapsedInput }.trim()
        } else {
            ""
        }
        readPath.takeIf { it.isNotEmpty() }?.let { studiedFiles += it }
        if (spec.digestBucket == ToolDigestBucket.Grep && presentation != null) {
            studiedFiles += presentation.grepGroups.map { it.file.trim() }.filter { it.isNotEmpty() }
        }
        if (spec.digestBucket == ToolDigestBucket.Shell && settledTool) {
            if (tool.isError || detailsFailed) bashFail++ else bashOk++
        }
        if (spec.digestBucket == ToolDigestBucket.Eval && settledTool) {
            if (tool.isError || detailsFailed) codeFail++ else codeOk++
        }
        if (!tool.running) {
            tool.durationMs?.takeIf { it > 0L }?.let {
                hasToolDuration = true
                durationSumMs += it
            }
        }
        // A failure counts as fixed only when the SAME tool on the
        // SAME target later succeeds (an unrelated success after an
        // intentional probe failure is not a fix).
        val failureTarget = when (spec.failureTarget) {
            ToolFailureTarget.RawArgs -> tool.args
            ToolFailureTarget.Todo -> todoFailureTarget(tool)
            ToolFailureTarget.Collapsed -> presentation?.collapsedInput.orEmpty()
        }
        val failureKey = name + "|" + failureTarget
        // A Denied outcome is neither a failure to queue nor a
        // success that fixes one: it leaves the ledger untouched.
        if (!tool.running && !denied) {
            errorsFixed += accumulateFailureFix(
                tool = tool,
                failureKey = failureKey,
                failedNow = (tool.isError || detailsFailed) && !benignSkip,
                pendingFailureIds = pendingFailureIds,
                fixedErrorIds = fixedErrorIds,
            )
        }
    }
    return TurnDigestResult(
        digest = TurnDigest(
            toolCount = tools.size,
            durationMs = durationMs?.takeIf { it > 0L }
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
                ?.let { tool ->
                    val identity = toolIdentity(tool.name, parseToolArgs(tool.args))
                    identity.xdDevice?.let { xdDeviceDisplayName(it) } ?: toolDisplayName(tool.name)
                }.orEmpty(),
            commandCount = commandCalls,
            changedCallCount = changedCalls,
            otherCount = otherCalls,
        ),
        presentations = presentations,
    )
}

/**
 * Records one tool outcome into the failure-fix ledger: a failure
 * queues its id under [failureKey]; a later success on the same key
 * pops the most recent queued failure as fixed. Returns 1 when this
 * tool fixed a queued failure, else 0.
 */
private fun accumulateFailureFix(
    tool: ToolRun,
    failureKey: String,
    failedNow: Boolean,
    pendingFailureIds: MutableMap<String, MutableList<String>>,
    fixedErrorIds: MutableSet<String>,
): Int = if (failedNow) {
    pendingFailureIds.getOrPut(failureKey) { ArrayList() } += tool.id
    0
} else {
    val pending = pendingFailureIds[failureKey]
    if (pending.isNullOrEmpty()) {
        0
    } else {
        fixedErrorIds += pending.removeAt(pending.lastIndex)
        1
    }
}

/** Failed-tool count label for the digest header (`×N`), null when no
 *  tool in the group failed (§8). Policy denials and benign/cancelled
 *  skips are not failures and never enter the error badge count. */
internal fun digestFailedCountLabel(tools: List<ToolRun>): String? =
    tools.count { toolStatusKind(it) == ToolStatusKind.Failed && !it.isBenignSkip() }
        .takeIf { it > 0 }
        ?.let { "×$it" }

/** Turn-duration pill label: null while running (the live exec pill
 *  ticks; a second ticking pill would flicker). Pure helper kept for
 *  its tests; the semantic header no longer renders a duration chip. */
internal fun turnPillLabelOf(digest: TurnDigest): String? =
    if (digest.isRunning) null else digest.durationMs?.let { formatDuration(it) }

/** Localized label set shared by the digest header and tool rows so
 *  a reused digest presentation renders identically to the card's
 *  own. Resources join the remember keys so a locale change
 *  rebuilds instead of serving stale plurals. */
private data class DigestLabels(
    val grepSkippedLabel: (Int) -> String,
    val customAnswerLabel: (String) -> String,
    val factsLabels: DetailsFactsLabels,
)

@Composable
private fun rememberDigestLabels(): DigestLabels {
    val resources = LocalContext.current.resources
    val customAnswerPrefix = stringResource(R.string.tool_ask_custom_answer)
    val factsLabels = rememberDetailsFactsLabels()
    return remember(resources, customAnswerPrefix, factsLabels) {
        DigestLabels(
            grepSkippedLabel = { count -> resources.getQuantityString(R.plurals.tool_grep_skipped_count, count, count) },
            customAnswerLabel = { text -> "$customAnswerPrefix $text" },
            factsLabels = factsLabels,
        )
    }
}

/**
 * One segment of the digest group's single continuous 1.5dp guide
 * (prototype `.cluster.is-list::before`): each flat row draws its
 * segment extended across the LazyColumn spacing gap toward its
 * neighbours (all segments same group color, so joints are
 * invisible), with corner rounding only at the true group ends.
 * RTL-aware start edge.
 */
@Composable
private fun Modifier.digestGroupStripe(
    activeColor: Color,
    idleColor: Color,
    active: Boolean,
    extendTop: Boolean,
    extendBottom: Boolean,
    roundTop: Boolean,
    roundBottom: Boolean,
): Modifier {
    val stripeWidth = CHAT_GUIDE_WIDTH
    val cornerRadius = LocalAragentDimensTokens.current.stripeRailCornerRadius
    val spacingPx = with(LocalDensity.current) {
        LocalAragentSpacingTokens.current.md.toPx()
    }
    val pulse = rememberStripePulse(active)
    return drawBehind {
        val widthPx = stripeWidth.toPx().coerceAtMost(size.width)
        if (widthPx <= 0f || size.height <= 0f) return@drawBehind
        val radiusPx = cornerRadius.toPx().coerceIn(0f, widthPx / 2f)
        val x = if (layoutDirection == LayoutDirection.Rtl) size.width - widthPx else 0f
        val top = if (extendTop) -spacingPx else 0f
        val bottom = size.height + if (extendBottom) spacingPx else 0f
        val path = Path().apply {
            val tl = if (roundTop) radiusPx else 0f
            val tr = tl
            val bl = if (roundBottom) radiusPx else 0f
            val br = bl
            moveTo(x + tl, top)
            lineTo(x + widthPx - tr, top)
            if (tr > 0f) arcTo(Rect(x + widthPx - 2f * tr, top, x + widthPx, top + 2f * tr), -90f, 90f, false)
            lineTo(x + widthPx, bottom - br)
            if (br > 0f) arcTo(Rect(x + widthPx - 2f * br, bottom - 2f * br, x + widthPx, bottom), 0f, 90f, false)
            lineTo(x + bl, bottom)
            if (bl > 0f) arcTo(Rect(x, bottom - 2f * bl, x + 2f * bl, bottom), 90f, 90f, false)
            lineTo(x, top + tl)
            if (tl > 0f) arcTo(Rect(x, top, x + 2f * tl, top + 2f * tl), 180f, 90f, false)
            close()
        }
        val color = lerp(idleColor, activeColor, pulse.idleBlend.value)
        drawPath(path, color.copy(alpha = color.alpha * pulse.alpha.value))
    }
}

/**
 * Digest header row for a run of 2+ tools: one semantic summary line
 * by call type (max 2 categories plus "+K" overflow), an error badge
 * (failed calls only) and the chevron. The text stays neutral
 * `onSurfaceVariant`; failures surface through the badge, never a red
 * header. Running state pulses the shared 1.5dp group guide.
 * Flat LazyColumn item (key `digest-header-<turnKey>`); the run's
 * tools are separate [DigestToolRow] items below it, shown only while
 * [expanded] (collapsed by default).
 */
@Composable
fun TurnDigestHeaderRow(
    tools: List<ToolRun>,
    expanded: Boolean,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
) {
    if (tools.isEmpty()) return
    val labels = rememberDigestLabels()
    val digest = remember(tools, labels) {
        summarizeTurnDigestWithPresentations(
            tools = tools,
            grepSkippedLabel = labels.grepSkippedLabel,
            customAnswerLabel = labels.customAnswerLabel,
            factsLabels = labels.factsLabels,
        )
    }.digest
    val summarySelection = remember(digest) {
        selectDigestSummary(digestSummaryEntries(digest))
    }
    val summaryText = digestSummaryLine(summarySelection)
    val failedLabel = remember(tools) { digestFailedCountLabel(tools) }
    val digestSemiBold = normalizedFontWeight(
        FontWeight.SemiBold, systemFontWeightAdjustment(),
    )
    val stripeColors = LocalAragentStripeColors.current
    val activeStripe = tools.any { it.running }
    val spacing = LocalAragentSpacingTokens.current
    val expandStateDescription = stringResource(
        if (expanded) R.string.tool_collapse_details else R.string.tool_expand_details,
    )
    // §1.5: the header carries no fill and no border — only the 1.5dp
    // guide at its left edge, continuous across the flat rows.
    Box(
        modifier = modifier
            .fillMaxWidth()
            .digestGroupStripe(
                activeColor = stripeColors.listActive,
                idleColor = stripeColors.listIdle,
                active = activeStripe,
                extendTop = false,
                extendBottom = expanded,
                roundTop = true,
                roundBottom = !expanded,
            )
            .padding(start = spacing.md, end = spacing.sm),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = spacing.xxl)
                .clickable(onClick = onToggle)
                .semantics { stateDescription = expandStateDescription }
                .padding(vertical = spacing.xs),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(spacing.xs),
        ) {
            Text(
                text = summaryText,
                style = MaterialTheme.typography.labelMedium.copy(fontWeight = digestSemiBold),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                softWrap = false,
                modifier = Modifier.weight(1f),
            )
            if (failedLabel != null) {
                SoftErrorBadge(text = failedLabel)
            }
            ChevronGlyph(expanded = expanded)
        }
    }
}

/** Localized semantic summary line: visible categories joined by a
 *  middot plus the compact "+K" overflow, e.g.
 *  "1 command completed · 1 file read · +1". */
@Composable
private fun digestSummaryLine(selection: DigestSummarySelection): String {
    val labels = ArrayList<String>(selection.visible.size + 1)
    selection.visible.forEach { entry ->
        labels += digestSummaryCategoryLabel(entry)
    }
    if (selection.overflow > 0) {
        labels += stringResource(R.string.turn_digest_overflow, selection.overflow)
    }
    return labels.joinToString(" · ")
}

@Composable
private fun digestSummaryCategoryLabel(entry: DigestSummaryEntry): String = when (entry.kind) {
    DigestSummaryKind.Commands -> pluralStringResource(
        R.plurals.turn_digest_commands_completed,
        entry.count,
        entry.count,
    )
    DigestSummaryKind.Reads -> pluralStringResource(
        R.plurals.turn_digest_reads_completed,
        entry.count,
        entry.count,
    )
    DigestSummaryKind.Changes -> pluralStringResource(
        R.plurals.turn_digest_files_changed,
        entry.count,
        entry.count,
    )
    DigestSummaryKind.Searches -> pluralStringResource(
        R.plurals.turn_digest_searches_count,
        entry.count,
        entry.count,
    )
    DigestSummaryKind.Other -> pluralStringResource(
        R.plurals.turn_digest_actions_count,
        entry.count,
        entry.count,
    )
}

/**
 * Standalone single tool card (run of exactly 1 — prototype
 * `isList = count > 1`): the plain [ToolExecutionCard] with no
 * stripe/list chrome, mirroring [DigestToolRow] only in the
 * hoisted expansion reporting, so a card the user opened while
 * single stays open (and opens the list) once a second tool
 * arrives (prototype branch B / `hasOpenChild`).
 */
@Composable
fun StandaloneToolCard(
    tool: ToolRun,
    forcedExpandedToolIds: Set<String>,
    onExpansionChange: (String, Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    CompositionLocalProvider(
        LocalToolExpansionReporter provides onExpansionChange,
        LocalForcedExpandedToolIds provides forcedExpandedToolIds,
    ) {
        Box(modifier = modifier.fillMaxWidth()) {
            ToolExecutionCard(
                tool = tool,
                showTimestamp = false,
            )
        }
    }
}

/** Expanded groups with at least this many tools show the compact
 *  `Collapse (N)` footer row after the last tool. */
private const val DIGEST_COLLAPSE_MIN_TOOL_COUNT = 8

/**
 * Single tool card of a digest run as its own flat LazyColumn item
 * (key `tool-<id>`): the existing [ToolExecutionCard] path with the
 * digest composition locals — the gated presentation built for
 * this one tool, actions-list chrome, and the caller's hoisted
 * expansion reporter/forced-open set (the 1 -> 2+ transition keeps
 * a child the user opened open). The card's own fold lives inside
 * [ToolExecutionCard]; no group fold wraps this row.
 */
@Composable
fun DigestToolRow(
    tool: ToolRun,
    forcedExpandedToolIds: Set<String>,
    onExpansionChange: (String, Boolean) -> Unit,
    /** Whole-group active state (any tool in the run running):
     *  the group stripe takes this single color for every row. */
    groupRunning: Boolean,
    isLastInGroup: Boolean = false,
    modifier: Modifier = Modifier,
    /** Whole-group size; ≥8 rows in an expanded group render the compact
     *  `Collapse (N)` row after the last tool. */
    groupToolCount: Int = 0,
    onCollapseGroup: () -> Unit = {},
) {
    val labels = rememberDigestLabels()
    val presentations = remember(tool, labels) {
        summarizeTurnDigestWithPresentations(
            tools = listOf(tool),
            grepSkippedLabel = labels.grepSkippedLabel,
            customAnswerLabel = labels.customAnswerLabel,
            factsLabels = labels.factsLabels,
        ).presentations
    }
    val stripeColors = LocalAragentStripeColors.current
    CompositionLocalProvider(
        LocalToolPresentations provides presentations,
        LocalInActionsList provides true,
        LocalToolExpansionReporter provides onExpansionChange,
        LocalForcedExpandedToolIds provides forcedExpandedToolIds,
    ) {
        Box(
            modifier = modifier
                .fillMaxWidth()
                .digestGroupStripe(
                    activeColor = stripeColors.listActive,
                    idleColor = stripeColors.listIdle,
                    active = groupRunning,
                    extendTop = true,
                    extendBottom = !isLastInGroup,
                    roundTop = false,
                    roundBottom = isLastInGroup,
                )
                .padding(start = LocalAragentSpacingTokens.current.md, end = LocalAragentSpacingTokens.current.sm),
        ) {
            Column(modifier = Modifier.fillMaxWidth()) {
                ToolExecutionCard(
                    tool = tool,
                    showTimestamp = false,
                )
                if (isLastInGroup && groupToolCount >= DIGEST_COLLAPSE_MIN_TOOL_COUNT) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable(onClick = onCollapseGroup)
                            .padding(vertical = LocalAragentSpacingTokens.current.xs),
                    ) {
                        Text(
                            text = stringResource(R.string.digest_collapse_group, groupToolCount),
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
        }
    }
}
