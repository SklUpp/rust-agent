package dev.aragent.core.chatui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.padding
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.LayoutDirection
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentDimensTokens
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Icon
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.ExpandableChevronVariant
import dev.aragent.core.ui.ExpandableSection
import dev.aragent.core.ui.formatDuration
import dev.aragent.core.ui.LocalAragentStripeColors
import dev.aragent.core.ui.MetaDivider
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.rememberStripePulse
import dev.aragent.core.ui.systemFontWeightAdjustment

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
)

/** One header segment: plain [text], or a fact carrying a leading
 *  vector [icon] (Cards+Cleanup owner: processed-files/duration in
 *  the group header render with Folder/Clock vector icons). */
internal data class DigestHeaderSegment(
    val text: String,
    val icon: androidx.compose.ui.graphics.vector.ImageVector? = null,
)

/**
 * Digest header segments from already-pluralized resource segments:
 * collapsed shows "N actions", <last tool> ([TurnDigest.currentToolName]);
 * expanded shows "N actions" plus the files-changed segment only when
 * [filesChangedLabel] is non-null (filesChanged > 0). Optional
 * [facts] follow the summary segments in both states; icon-bearing
 * facts render their [DigestHeaderSegment.icon] before the text.
 * The composable renders MetaDivider between adjacent segments
 * (no dot/pipe joins).
 */
internal fun turnDigestHeaderSegments(
    digest: TurnDigest,
    actionsLabel: String,
    filesChangedLabel: String?,
    expanded: Boolean,
    facts: List<DigestHeaderSegment?> = emptyList(),
): List<DigestHeaderSegment> {
    val actions = actionsLabel.takeIf { it.isNotBlank() }?.let { DigestHeaderSegment(it) }
    val factSegments = facts.filterNotNull().filter { it.text.isNotBlank() }
    val headline = if (!expanded && digest.currentToolName.isNotBlank()) {
        listOfNotNull(actions, DigestHeaderSegment(digest.currentToolName))
    } else {
        listOfNotNull(actions, filesChangedLabel?.takeIf { it.isNotBlank() }?.let { DigestHeaderSegment(it) })
    }
    return headline + factSegments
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
            else -> Unit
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
 *  tool in the group failed (§8). Policy denials are not failures and
 *  never enter the count. Ordering in the header facts places it last. */
internal fun digestFailedCountLabel(tools: List<ToolRun>): String? =
    tools.count { toolStatusKind(it) == ToolStatusKind.Failed }.takeIf { it > 0 }?.let { "×$it" }

/** Turn-duration pill label: null while running (the live exec pill
 *  ticks; a second ticking pill would flicker). Pure helper kept
 *  for its tests; the header renders duration as a plain text fact,
 *  not a pill. */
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
 * One segment of the digest group's single continuous 4dp stripe
 * (prototype `.cluster.is-list::before`): each flat row draws its
 * segment extended across the LazyColumn spacing gap toward its
 * neighbours (all segments same group color, so joints are
 * invisible), with corner rounding only at the true group ends.
 * RTL-aware start edge, same tokens as `verticalStripeRail`.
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
    val stripeWidth = LocalAragentDimensTokens.current.stripeRailWidth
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
 * Digest header row for a run of 2+ tools: summary text
 * (collapsed "N actions" + last-tool segment, expanded
 * "N actions" + files-changed segment, joined by MetaDivider),
 * processed-files and duration
 * facts, and chevron. Failed runs use the error stripe color;
 * running/active state uses the active stripe color.
 * Flat LazyColumn item (key `digest-header-<turnKey>`); the
 * run's tools are separate [DigestToolRow] items below it,
 * shown only while [expanded] (collapsed by default).
 * No nested tool bodies and no [FoldVisibility] group wrap here.
 */
// Expanded: processed-files segment (union incl. changed) replaces
// the changed-only segment — showing both restates the changed subset.
@Composable
private fun digestFilesChangedLabel(expanded: Boolean, changedFiles: List<String>): String? =
    if (expanded || changedFiles.isEmpty()) {
        null
    } else {
        pluralStringResource(R.plurals.turn_digest_files_changed, changedFiles.size, changedFiles.size)
    }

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
    val digestKind = remember(tools) { aggregateToolStatusKind(tools) }
    val digestSemiBold = normalizedFontWeight(
        FontWeight.SemiBold, systemFontWeightAdjustment(),
    )
    // Total duration is rendered as a plain header text segment (not a
    // pill), matching the processed-files fact; no leading icon.
    // §1.5: the header carries no fill and no border — only the 4dp
    // stripe at its left edge: error color when the run failed, active
    // blue while any tool runs, idle once settled. The stripe is one
    // continuous segment per flat row (extended across the gaps, see
    // [digestGroupStripe]) so header and tools read as one list.
    val stripeColors = LocalAragentStripeColors.current
    // Outer group stripe is one color family (§8): active while any tool
    // runs, idle otherwise; failures show only via the ×N fact / red title
    // and the expanded tool's internal 2dp error rail.
    val activeStripe = tools.any { it.running }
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
            .padding(start = LocalAragentSpacingTokens.current.md, end = LocalAragentSpacingTokens.current.sm),
    ) {
        val expandStateDescription = stringResource(if (expanded) R.string.tool_collapse_details else R.string.tool_expand_details)
        ExpandableSection(
            expanded = expanded,
            onToggle = onToggle,
            modifier = Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(topStart = 14.dp, topEnd = 14.dp)),
            chevronVariant = ExpandableChevronVariant.Hidden,
            stateDescription = expandStateDescription,
            contentPadding = PaddingValues(horizontal = LocalAragentSpacingTokens.current.sm),
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
        ) {
            val processedFilesCount = (digest.changedFiles + digest.studiedFiles).distinct().size
            val processedFilesLabel = if (processedFilesCount > 0) {
                pluralStringResource(R.plurals.tool_read_files_count, processedFilesCount, processedFilesCount)
            } else {
                null
            }
            val durationLabel = digest.durationMs?.let { formatDuration(it) }
            // Package 6 (owner): warn (failed count) only when collapsed.
            val failedLabel = if (expanded) null else remember(tools) { digestFailedCountLabel(tools) }
            val headerSegments = turnDigestHeaderSegments(
                digest = digest,
                actionsLabel = pluralStringResource(R.plurals.turn_digest_actions_count, digest.toolCount, digest.toolCount),
                filesChangedLabel = digestFilesChangedLabel(expanded, digest.changedFiles),
                expanded = expanded,
                facts = listOf(
                    processedFilesLabel?.let {
                        DigestHeaderSegment(text = it, icon = AragentIcons.Outlined.Folder)
                    },
                    durationLabel?.let {
                        DigestHeaderSegment(text = it, icon = AragentIcons.Outlined.Clock)
                    },
                    failedLabel?.let { DigestHeaderSegment(text = it) },
                ),
            )
            // Status colors: failed rows red text only; running and
            // pending render normal/dim text — no warning/error fills.
            val digestNameColor = when (digestKind) {
                ToolStatusKind.Failed -> MaterialTheme.colorScheme.error
                ToolStatusKind.Denied -> MaterialTheme.colorScheme.onSurfaceVariant
                ToolStatusKind.Pending ->
                    MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60)
                else -> MaterialTheme.colorScheme.onSurfaceVariant
            }
            // Weighted segments own the flexible width (ellipsize);
            // the chevron sits at the far end (prototype
            // margin-left:auto), always visible.
            DigestHeaderSegmentsRow(
                segments = headerSegments,
                color = digestNameColor,
                semiBold = digestSemiBold,
                modifier = Modifier.weight(1f),
            )
            ChevronGlyph(expanded = expanded)
        }
    }
}

/** Segment strip of the digest header: MetaDivider-joined segments;
 *  icon-bearing facts render their vector before the text
 *  (Cards+Cleanup: Folder/Clock). Extracted to keep
 *  [TurnDigestHeaderRow] under the complexity gate. */
@Composable
@Suppress("FunctionNaming")
private fun DigestHeaderSegmentsRow(
    segments: List<DigestHeaderSegment>,
    color: Color,
    semiBold: FontWeight,
    modifier: Modifier = Modifier,
) {
    Row(
        modifier = modifier,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        segments.forEachIndexed { index, segment ->
            if (index > 0) MetaDivider()
            if (segment.icon != null) {
                Icon(
                    imageVector = segment.icon,
                    contentDescription = null,
                    tint = color,
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                )
                Spacer(modifier = Modifier.width(LocalAragentSpacingTokens.current.xxs))
            }
            Text(
                text = segment.text,
                style = MaterialTheme.typography.labelMedium.copy(fontWeight = semiBold),
                color = color,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                softWrap = false,
            )
        }
    }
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
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = LocalAragentSpacingTokens.current.sm),
                ) {
                    ToolExecutionCard(
                        tool = tool,
                        showTimestamp = false,
                    )
                }
                if (isLastInGroup && groupToolCount >= DIGEST_COLLAPSE_MIN_TOOL_COUNT) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable(onClick = onCollapseGroup)
                            .padding(
                                horizontal = LocalAragentSpacingTokens.current.sm,
                                vertical = LocalAragentSpacingTokens.current.xs,
                            ),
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
