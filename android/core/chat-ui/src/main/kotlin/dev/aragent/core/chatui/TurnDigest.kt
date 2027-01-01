package dev.aragent.core.chatui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.draw.clip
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
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.remember
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.formatDuration
import dev.aragent.core.ui.LocalAragentStripeColors
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.rememberStripePulse
import dev.aragent.core.ui.systemFontWeightAdjustment
import dev.aragent.core.ui.tnum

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
    /** Operation count per semantic group category (all recognized calls
     *  including aliases, wave 2.2); zero-count categories are absent. */
    val groupOps: Map<DigestGroupKind, Int> = emptyMap(),
    /** Red failed badge count (non-benign failures only). */
    val failedCount: Int = 0,
    /** Yellow warning badge count: settled tools' warning badge sums. */
    val warningCount: Int = 0,
    /** Neutral skipped badge count: benign skips and policy denials. */
    val skippedCount: Int = 0,
)

/** Semantic group categories of the digest header (PLAN.md Supplement 7
 *  wave 2.2), in fixed display priority order. */
internal enum class DigestGroupKind {
    Explored,
    Ran,
    Edited,
    WebSearches,
    Fetched,
    Subagents,
    Memory,
    Todo,
    Asked,
}

/** One digest group: [count] is displayed (distinct files for Edited),
 *  [ops] is the tool-call count behind it for the `+K` overflow fold. */
@Immutable
internal data class DigestGroupEntry(
    val kind: DigestGroupKind,
    val count: Int,
    val ops: Int = count,
)

/** Whole-category fit for the single header line: [visible] categories
 *  stay, [overflowOps] tool calls fold into `+K` (0 when all fit). */
@Immutable
internal data class DigestGroupSelection(
    val visible: List<DigestGroupEntry>,
    val overflowOps: Int,
)

/** Semantic category of one tool call, honoring [toolIdentity]
 *  normalization (case, xd:// device aliases) and host tool-name
 *  aliases. Unrecognized tools (think/custom) return null. */
internal fun digestGroupKindOf(
    toolName: String,
    args: Map<String, JsonValue>? = null,
): DigestGroupKind? =
    digestGroupKindOfCanonical(toolIdentity(toolName, args).canonicalName)

private fun digestGroupKindOfCanonical(canonicalName: String): DigestGroupKind? = when (canonicalName) {
    "read", "read_file", "grep", "ast_grep", "glob", "find" -> DigestGroupKind.Explored
    "bash", "shell", "eval", "git" -> DigestGroupKind.Ran
    "edit", "write", "apply_patch", "patch", "ast_edit" -> DigestGroupKind.Edited
    "web_search", "websearch" -> DigestGroupKind.WebSearches
    "web_fetch", "webfetch" -> DigestGroupKind.Fetched
    "task", "subagent" -> DigestGroupKind.Subagents
    "memory", "recall", "retain", "reflect", "memory_edit", "session_search" -> DigestGroupKind.Memory
    "todo" -> DigestGroupKind.Todo
    "ask" -> DigestGroupKind.Asked
    else -> null
}

/** Semantic group breakdown in fixed priority order with zero groups
 *  dropped. Edited shows distinct changed files when parsed, else its
 *  call count; [DigestGroupEntry.ops] always stays the call count. */
internal fun digestGroupEntries(digest: TurnDigest): List<DigestGroupEntry> {
    val entries = ArrayList<DigestGroupEntry>()
    DigestGroupKind.entries.forEach { kind ->
        val ops = digest.groupOps[kind] ?: 0
        if (kind == DigestGroupKind.Edited) {
            if (ops > 0) {
                val files = digest.changedFiles.size.takeIf { it > 0 } ?: ops
                entries += DigestGroupEntry(kind, count = files, ops = ops)
            }
        } else if (ops > 0) {
            entries += DigestGroupEntry(kind, count = ops, ops = ops)
        }
    }
    return entries
}

/** Choose the longest prefix of whole categories that fits
 *  [availableWidthPx] together with the trailing `+K` overflow badge;
 *  K is the sum of [DigestGroupEntry.ops] hidden by the fold. Widths are
 *  measured by the caller (TextMeasurer) and injected, so the decision
 *  stays pure and unit-testable. A category is included only whole —
 *  never cut mid-word; when even the badge alone exceeds the width the
 *  selection keeps zero categories and reports the full fold. */
internal fun selectDigestGroups(
    entries: List<DigestGroupEntry>,
    availableWidthPx: Int,
    labelWidthPx: (DigestGroupEntry) -> Int,
    separatorWidthPx: Int,
    overflowWidthPx: (Int) -> Int,
): DigestGroupSelection {
    if (entries.isEmpty()) return DigestGroupSelection(emptyList(), 0)
    val widths = IntArray(entries.size) { labelWidthPx(entries[it]) }
    val available = availableWidthPx.coerceAtLeast(0)
    fun rowWidth(count: Int): Int {
        var sum = 0
        for (index in 0 until count) sum += widths[index]
        return if (count <= 0) sum else sum + separatorWidthPx * (count - 1)
    }
    val allFit = rowWidth(entries.size) <= available
    var selection: DigestGroupSelection? = if (allFit) {
        DigestGroupSelection(entries, 0)
    } else {
        null
    }
    var visibleCount = entries.size - 1
    while (selection == null && visibleCount >= 0) {
        val hiddenOps = entries.drop(visibleCount).sumOf { it.ops }
        if (hiddenOps > 0) {
            val overflowWidth = overflowWidthPx(hiddenOps)
            val total = if (visibleCount == 0) {
                overflowWidth
            } else {
                rowWidth(visibleCount) + separatorWidthPx + overflowWidth
            }
            if (total <= available) {
                selection = DigestGroupSelection(entries.take(visibleCount), hiddenOps)
            }
        }
        visibleCount--
    }
    return selection ?: DigestGroupSelection(emptyList(), entries.sumOf { it.ops })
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
    val groupOps = LinkedHashMap<DigestGroupKind, Int>()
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
    var warningCount = 0
    var skippedCount = 0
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
        // Oversized payloads (>64KiB) skip the synchronous digest build:
        // the header stays a lightweight preview and the tool card
        // itself builds its presentation async on Dispatchers.Default
        // (see ToolExecutionCard's async gate).
        val presentationTooLarge =
            toolPresentationPayloadChars(tool) > TOOL_PRESENTATION_ASYNC_MIN_CHARS
        val presentation = if (!presentationTooLarge && spec.needsPresentationForDigest(tool.running)) {
            buildToolPresentation(
                tool,
                grepSkippedLabel = grepSkippedLabel,
                customAnswerLabel = customAnswerLabel,
                factsLabels = factsLabels,
            )
        } else {
            null
        }
        if (benignSkip || denied) skippedCount++
        if (!tool.running && presentation != null) {
            warningCount += presentation.warnings.badgeCount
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
        digestGroupKindOfCanonical(name)?.let { kind ->
            groupOps[kind] = (groupOps[kind] ?: 0) + 1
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
        // A tool whose presentation was skipped due to size cannot
        // resolve its Collapsed target (empty key would collide with
        // every same-named tool); keep its ledger state untouched.
        val unresolvedCollapsed =
            presentation == null && spec.failureTarget == ToolFailureTarget.Collapsed
        if (!tool.running && !denied && !unresolvedCollapsed) {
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
            groupOps = groupOps,
            failedCount = digestFailedToolCount(tools),
            warningCount = warningCount,
            skippedCount = skippedCount,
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

/** Single source of the failed-tool count shared by the digest badge
 *  and session info. Policy denials and benign/cancelled skips are not
 *  failures. */
fun digestFailedToolCount(tools: List<ToolRun>): Int =
    tools.count { toolStatusKind(it) == ToolStatusKind.Failed && !it.isBenignSkip() }

/** Failed-tool count label for the digest header (`×N`), null when no
 *  tool in the group failed (§8). Policy denials and benign/cancelled
 *  skips are not failures and never enter the error badge count. */
internal fun digestFailedCountLabel(tools: List<ToolRun>): String? =
    digestFailedToolCount(tools)
        .takeIf { it > 0 }
        ?.let { "×$it" }

/** Settled turn-duration pill label: null while running (the live
 *  aggregate ticks instead, see [digestTimePillLabel]). */
internal fun turnPillLabelOf(digest: TurnDigest): String? =
    if (digest.isRunning) null else digest.durationMs?.let { formatDuration(it) }

/** Aggregate time-pill label for the digest header contour: the live
 *  aggregate ([aggregatePillLabel] — settled durations plus running
 *  elapsed when [nowMs] is supplied from the ticker) while running,
 *  else the settled turn duration. Null when no duration is known.
 *  Pure; unit-tested. */
internal fun digestTimePillLabel(
    tools: List<ToolRun>,
    digest: TurnDigest,
    nowMs: Long?,
): String? = aggregatePillLabel(tools, nowMs) ?: turnPillLabelOf(digest)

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
 * Digest header row for a run of 2+ tools: semantic category groups
 * (Explored/Ran/Edited/Web searches/Fetched/Subagents/Memory/Todo/Asked)
 * on one line, whole categories fitted by TextMeasurer with the hidden
 * calls folded into `+K`, plus the error badge and chevron. The header
 * carries no vertical stripe — the group guide runs only along the
 * nested cards below — and sits on the same left feed axis as them.
 * Failures surface through the badge, never a red header. Flat
 * LazyColumn item (key `digest-header-<turnKey>`); the run's tools are
 * separate [DigestToolRow] items below it, shown only while [expanded].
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
    val entries = remember(digest) { digestGroupEntries(digest) }
    val entryLabels = ArrayList<DigestGroupLabel>(entries.size)
    entries.forEach { entry -> entryLabels += digestGroupLabel(entry.kind, entry.count) }
    val emptySummary = if (entries.isEmpty()) {
        pluralStringResource(R.plurals.turn_digest_actions_count, digest.toolCount, digest.toolCount)
    } else {
        ""
    }
    val failedBadgeDescription = stringResource(
        R.string.turn_digest_badge_failed, digest.failedCount,
    )
    val warningBadgeDescription = stringResource(
        R.string.turn_digest_badge_warning, digest.warningCount,
    )
    val skippedBadgeDescription = stringResource(
        R.string.turn_digest_badge_skipped, digest.skippedCount,
    )
    val statusColors = LocalStatusColors.current
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    val measurer = rememberTextMeasurer()
    val resources = LocalContext.current.resources
    val digestSemiBold = normalizedFontWeight(
        FontWeight.SemiBold, systemFontWeightAdjustment(),
    )
    val textStyle = MaterialTheme.typography.labelMedium
        .copy(fontWeight = digestSemiBold)
        .tnum
    val verbColor = MaterialTheme.colorScheme.onSurfaceVariant
    val detailColor = MaterialTheme.colorScheme.onSurface
    val textSpec = remember(textStyle, verbColor, detailColor, measurer, resources) {
        DigestGroupTextSpec(
            style = textStyle,
            verbColor = verbColor,
            detailColor = detailColor,
            measure = { text -> measureDigestText(measurer, text, textStyle) },
            overflowLabel = { ops -> resources.getString(R.string.turn_digest_overflow, ops) },
        )
    }
    val expandStateDescription = stringResource(
        if (expanded) R.string.tool_collapse_details else R.string.tool_expand_details,
    )
    // Aggregate time restored as a small pill embedded in the header
    // contour's bottom-right edge (left of the chevron column):
    // visible in both collapsed and expanded states because the
    // header row always renders. The digest rows are separate
    // LazyColumn items in the host, so the contour wraps this header
    // row; expanded rows render below it outside the contour.
    // Running groups tick via the shared ticker (derivedStateOf, so
    // only this label recomposes per tick); the pill is static (no
    // animation), and its colors are theme tokens.
    val ticker = LocalTickerMs.current
    val tickEnabled = remember(tools) { aggregateElapsedTickEnabled(tools) }
    val timePillLabel: String? by remember(tools, digest, tickEnabled) {
        derivedStateOf {
            val nowMs = if (tickEnabled) {
                ticker.value.takeIf { it > 0L } ?: System.currentTimeMillis()
            } else {
                null
            }
            digestTimePillLabel(tools, digest, nowMs)
        }
    }
    val contourShape = RoundedCornerShape(TOOL_CONTAINER_CORNER)
    Box(
        modifier = modifier
            .fillMaxWidth()
            .padding(start = spacing.md, end = spacing.sm)
            .border(1.dp, MaterialTheme.colorScheme.outlineVariant, contourShape)
            .clip(contourShape),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = dimens.touchTarget)
                .clickable(onClick = onToggle)
                .semantics { stateDescription = expandStateDescription }
                // Inner horizontal inset inside the contour; the
                // bottom strip reserves room for the time pill so it
                // never overlaps the badges/chevron row.
                .padding(
                    start = spacing.sm,
                    end = spacing.sm,
                    bottom = if (timePillLabel != null) spacing.lg else 0.dp,
                ),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(spacing.xs),
        ) {
            if (entries.isEmpty()) {
                Text(
                    text = emptySummary,
                    style = textStyle,
                    color = verbColor,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    softWrap = false,
                    modifier = Modifier.weight(1f),
                )
            } else {
                digestGroupSummaryText(
                    entries = entries,
                    entryLabels = entryLabels,
                    spec = textSpec,
                    modifier = Modifier.weight(1f),
                )
            }
            if (digest.failedCount > 0) {
                DigestCountBadge(
                    symbol = "⊘",
                    count = digest.failedCount,
                    textColor = MaterialTheme.colorScheme.onErrorContainer,
                    containerColor = MaterialTheme.colorScheme.errorContainer.copy(
                        alpha = AragentAlpha.alpha75,
                    ),
                    description = failedBadgeDescription,
                )
            }
            if (digest.warningCount > 0) {
                DigestCountBadge(
                    symbol = "⚠",
                    count = digest.warningCount,
                    textColor = statusColors.onWarningContainer,
                    containerColor = statusColors.warningContainer,
                    description = warningBadgeDescription,
                )
            }
            if (digest.skippedCount > 0) {
                DigestCountBadge(
                    symbol = "»",
                    count = digest.skippedCount,
                    textColor = MaterialTheme.colorScheme.onSurfaceVariant,
                    containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                    description = skippedBadgeDescription,
                )
            }
            // Group chevron reads at onSurface brightness; nested card
            // chevrons keep onSurfaceVariant, so they read dimmer.
            MaterialTheme(
                colorScheme = MaterialTheme.colorScheme.copy(
                    onSurfaceVariant = MaterialTheme.colorScheme.onSurface,
                ),
            ) {
                ChevronGlyph(expanded = expanded)
            }
        }
        timePillLabel?.let { label ->
            // Draw-only overlay (no pointer input): clicks still
            // reach the header toggle underneath.
            Box(
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(
                        end = dimens.touchTarget + spacing.xs,
                        bottom = spacing.xxs,
                    ),
            ) {
                DigestTimePill(label = label)
            }
        }
    }
}

/** Aggregate time pill on the digest header contour: the shared meta
 *  pill visuals ringed by the contour outline color so it reads as
 *  embedded in the contour border. Non-clickable text. */
@Composable
@Suppress("FunctionNaming")
private fun DigestTimePill(label: String) {
    val spacing = LocalAragentSpacingTokens.current
    val shape = RoundedCornerShape(spacing.dense)
    Box(
        modifier = Modifier
            .clip(shape)
            .border(1.dp, MaterialTheme.colorScheme.outlineVariant, shape),
    ) {
        ToolMetaPill(spec = MetaPillSegment(text = label))
    }
}

/** Unweighted count badge sibling in the digest header (`⊘`/`⚠`/`»`). */
@Composable
@Suppress("FunctionNaming")
private fun DigestCountBadge(
    symbol: String,
    count: Int,
    textColor: Color,
    containerColor: Color,
    description: String,
) {
    if (count <= 0) return
    val spacing = LocalAragentSpacingTokens.current
    Text(
        text = "$symbol $count",
        style = MaterialTheme.typography.labelSmall,
        color = textColor,
        maxLines = 1,
        softWrap = false,
        modifier = Modifier
            .semantics { contentDescription = description }
            .background(color = containerColor, shape = RoundedCornerShape(spacing.xs))
            .padding(horizontal = spacing.dense, vertical = spacing.xxs),
    )
}

private const val DIGEST_GROUP_SEPARATOR = " · "

/** Text styling and measuring closures shared by the group summary
 *  composable so its parameter list stays small. */
private data class DigestGroupTextSpec(
    val style: TextStyle,
    val verbColor: Color,
    val detailColor: Color,
    val measure: (AnnotatedString) -> Int,
    val overflowLabel: (Int) -> String,
)

/** Measured single-line semantic summary: measures each whole category
 *  label, the separator and the `+K` badge with the spec's measurer,
 *  then renders only the longest whole-category prefix that fits. */
@Composable
private fun digestGroupSummaryText(
    entries: List<DigestGroupEntry>,
    entryLabels: List<DigestGroupLabel>,
    spec: DigestGroupTextSpec,
    modifier: Modifier = Modifier,
) {
    val density = LocalDensity.current
    BoxWithConstraints(modifier = modifier) {
        val availablePx = with(density) { maxWidth.roundToPx() }
        val summaryText = remember(entries, entryLabels, spec, availablePx) {
            buildDigestGroupSummaryText(entries, entryLabels, spec, availablePx)
        }
        Text(
            text = summaryText,
            style = spec.style,
            color = spec.verbColor,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            softWrap = false,
        )
    }
}

/** Measure every whole category label, separator and `+K` badge with
 *  [DigestGroupTextSpec.measure] and build the fitted summary text. */
private fun buildDigestGroupSummaryText(
    entries: List<DigestGroupEntry>,
    entryLabels: List<DigestGroupLabel>,
    spec: DigestGroupTextSpec,
    availablePx: Int,
): AnnotatedString {
    val labelByEntry = entries.zip(entryLabels).toMap()
    val annotatedByEntry = entryLabels.map { label ->
        digestGroupAnnotated(label, spec.verbColor, spec.detailColor)
    }
    val labelWidths = entries.indices.associate { index ->
        entries[index] to spec.measure(annotatedByEntry[index])
    }
    val separatorWidth = spec.measure(
        buildAnnotatedString {
            withStyle(SpanStyle(color = spec.verbColor)) { append(DIGEST_GROUP_SEPARATOR) }
        },
    )
    val selection = selectDigestGroups(
        entries = entries,
        availableWidthPx = availablePx,
        labelWidthPx = { entry -> labelWidths.getValue(entry) },
        separatorWidthPx = separatorWidth,
        overflowWidthPx = { ops ->
            spec.measure(
                buildAnnotatedString {
                    withStyle(SpanStyle(color = spec.detailColor)) {
                        append(spec.overflowLabel(ops))
                    }
                },
            )
        },
    )
    return digestGroupSummaryAnnotated(
        selection = selection,
        labelByEntry = labelByEntry,
        verbColor = spec.verbColor,
        detailColor = spec.detailColor,
        overflowLabel = spec.overflowLabel,
    )
}

/** Localized parts of one semantic group label: [verb] renders at the
 *  dim tool-name tone, [detail] (count + unit) at normal brightness. */
@Immutable
private data class DigestGroupLabel(val verb: String, val detail: String)

@Composable
private fun digestGroupLabel(kind: DigestGroupKind, count: Int): DigestGroupLabel =
    DigestGroupLabel(
        verb = digestGroupVerbLabel(kind),
        detail = digestGroupDetailLabel(kind, count),
    )

@Composable
private fun digestGroupVerbLabel(kind: DigestGroupKind): String = stringResource(
    when (kind) {
        DigestGroupKind.Explored -> R.string.turn_digest_group_explored
        DigestGroupKind.Ran -> R.string.turn_digest_group_ran
        DigestGroupKind.Edited -> R.string.turn_digest_group_edited
        DigestGroupKind.WebSearches -> R.string.turn_digest_group_web_searches
        DigestGroupKind.Fetched -> R.string.turn_digest_group_fetched
        DigestGroupKind.Subagents -> R.string.turn_digest_group_subagents
        DigestGroupKind.Memory -> R.string.turn_digest_group_memory
        DigestGroupKind.Todo -> R.string.turn_digest_group_todo
        DigestGroupKind.Asked -> R.string.turn_digest_group_asked
    },
)

@Composable
private fun digestGroupDetailLabel(kind: DigestGroupKind, count: Int): String = when (kind) {
    DigestGroupKind.Explored -> pluralStringResource(
        R.plurals.turn_digest_group_explored_count, count, count,
    )
    DigestGroupKind.Ran -> pluralStringResource(
        R.plurals.turn_digest_group_ran_count, count, count,
    )
    DigestGroupKind.Edited -> pluralStringResource(
        R.plurals.turn_digest_group_edited_count, count, count,
    )
    DigestGroupKind.Fetched -> pluralStringResource(
        R.plurals.turn_digest_group_fetched_count, count, count,
    )
    DigestGroupKind.WebSearches,
    DigestGroupKind.Subagents,
    DigestGroupKind.Memory,
    DigestGroupKind.Todo,
    DigestGroupKind.Asked -> stringResource(R.string.turn_digest_group_count, count)
}

private fun digestGroupAnnotated(
    label: DigestGroupLabel,
    verbColor: Color,
    detailColor: Color,
): AnnotatedString = buildAnnotatedString {
    withStyle(SpanStyle(color = verbColor)) { append(label.verb) }
    append(" ")
    withStyle(SpanStyle(color = detailColor)) { append(label.detail) }
}

private fun digestGroupSummaryAnnotated(
    selection: DigestGroupSelection,
    labelByEntry: Map<DigestGroupEntry, DigestGroupLabel>,
    verbColor: Color,
    detailColor: Color,
    overflowLabel: (Int) -> String,
): AnnotatedString = buildAnnotatedString {
    selection.visible.forEachIndexed { index, entry ->
        if (index > 0) {
            withStyle(SpanStyle(color = verbColor)) { append(DIGEST_GROUP_SEPARATOR) }
        }
        val label = labelByEntry.getValue(entry)
        withStyle(SpanStyle(color = verbColor)) { append(label.verb) }
        append(" ")
        withStyle(SpanStyle(color = detailColor)) { append(label.detail) }
    }
    if (selection.overflowOps > 0) {
        if (selection.visible.isNotEmpty()) {
            withStyle(SpanStyle(color = verbColor)) { append(DIGEST_GROUP_SEPARATOR) }
        }
        withStyle(SpanStyle(color = detailColor)) { append(overflowLabel(selection.overflowOps)) }
    }
}

private fun measureDigestText(
    measurer: TextMeasurer,
    text: AnnotatedString,
    style: TextStyle,
): Int = measurer.measure(
    text = text,
    style = style,
    overflow = TextOverflow.Clip,
    softWrap = false,
    maxLines = 1,
).size.width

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
                            .clip(MaterialTheme.shapes.small)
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
