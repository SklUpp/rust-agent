package dev.aragent.core.chatui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.formatDuration

/**
 * Pure per-turn verb aggregation for the inline digest row. [durationMs]
 * is the caller-supplied turn duration (backend summary or wall clock)
 * when known; otherwise the sum of finished tool durations.
 */
internal data class TurnDigest(
    val toolCount: Int,
    val durationMs: Long?,
    val readCount: Int,
    val searchCount: Int,
    val changedFiles: List<String>,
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
)

private val DIGEST_CHANGED_NAMES = setOf("edit", "write", "apply_patch", "ast_edit")

internal fun summarizeTurnDigest(tools: List<ToolRun>, durationMs: Long? = null): TurnDigest {
    var reads = 0
    var searches = 0
    val changedFiles = LinkedHashSet<String>()
    var added = 0
    var removed = 0
    var bashOk = 0
    var bashFail = 0
    var codeOk = 0
    var codeFail = 0
    var errorsFixed = 0
    val pendingFailureIds = HashMap<String, MutableList<String>>()
    val fixedErrorIds = LinkedHashSet<String>()
    var spanStart: Long? = null
    var spanEnd: Long? = null
    for (tool in tools) {
        val name = tool.name.lowercase()
        val presentation = buildToolPresentation(tool)
        if (name in DIGEST_CHANGED_NAMES) {
            val stats = diffStatsOf(presentation.diffLines)
            added += stats.added
            removed += stats.removed
        }
        when {
            name == "read" -> reads++
            name in CONTEXT_TOOL_NAMES -> searches++
        }
        if (name in DIGEST_CHANGED_NAMES && presentation.collapsedInput.isNotBlank()) {
            changedFiles += presentation.collapsedInput
        }
        if (name == "bash" || name == "shell") {
            if (!tool.running) {
                if (tool.isError && !tool.isBenignSkip()) bashFail++ else if (!tool.isBenignSkip()) bashOk++
            }
        }
        if (name == "eval") {
            if (!tool.running) {
                if (tool.isError && !tool.isBenignSkip()) codeFail++ else if (!tool.isBenignSkip()) codeOk++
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
            val failureTarget = if (name == "eval") tool.args else presentation.collapsedInput
            val failureKey = name + "|" + failureTarget
            if (tool.isError && !tool.isBenignSkip()) {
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
    return TurnDigest(
        toolCount = tools.size,
        durationMs = durationMs?.takeIf { it > 0L } ?: spanMs,
        readCount = reads,
        searchCount = searches,
        changedFiles = changedFiles.toList(),
        added = added,
        removed = removed,
        bashSucceeded = bashOk,
        bashFailed = bashFail,
        codeSucceeded = codeOk,
        codeFailed = codeFail,
        errorsFixed = errorsFixed,
        fixedErrorIds = fixedErrorIds,
    )
}

/**
 * Inline expandable digest at the end of a completed turn: the summary
 * row toggles verb rows in place (no sheet). State is saveable per turn.
 */
@Composable
fun TurnDigestRow(
    turnKey: String,
    tools: List<ToolRun>,
    /** Renders the tool cards of the tapped verb category inside the
     *  expanded digest (completed turns visually live here, not as
     *  loose feed cards). */
    toolCardsContent: @Composable (List<ToolRun>) -> Unit = {},
    modifier: Modifier = Modifier,
) {
    if (tools.isEmpty()) return
    val digest = androidx.compose.runtime.remember(tools) {
        summarizeTurnDigest(tools)
    }
    var expanded by rememberSaveable(turnKey) { mutableStateOf(false) }
    var expandedCategory by rememberSaveable(turnKey) { mutableStateOf<String?>(null) }
    val studiedTools = remember(tools) { tools.filter { isContextToolName(it.name) } }
    val changedTools = remember(tools) { tools.filter { it.name.lowercase() in DIGEST_CHANGED_NAMES } }
    val ranTools = remember(tools) {
        tools.filter { it.name.equals("bash", true) || it.name.equals("shell", true) }
    }
    val codeTools = remember(tools) { tools.filter { it.name.equals("eval", true) } }
    val errorTools = remember(tools, digest.fixedErrorIds) {
        tools.filter { it.id in digest.fixedErrorIds }
    }
    val otherTools = remember(tools) {
        tools.filter { tool ->
            val n = tool.name.lowercase()
            !isContextToolName(tool.name) && n !in DIGEST_CHANGED_NAMES &&
                n != "bash" && n != "shell" && n != "eval"
        }
    }
    fun toggleCategory(category: String) {
        expandedCategory = if (expandedCategory == category) null else category
    }
    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(MaterialTheme.shapes.small)
            .background(MaterialTheme.colorScheme.surfaceContainer)
            .border(LocalAragentSpacingTokens.current.hairline, MaterialTheme.colorScheme.outlineVariant, MaterialTheme.shapes.small)
            .padding(horizontal = LocalAragentSpacingTokens.current.md, vertical = LocalAragentSpacingTokens.current.sm),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
                .clickable { expanded = !expanded }
                .padding(vertical = LocalAragentSpacingTokens.current.xxs),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
        ) {
            Icon(
                imageVector = AragentIcons.Outlined.Checklist,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
            )
            Text(
                text = pluralStringResource(R.plurals.turn_digest_actions, digest.toolCount, digest.toolCount),
                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.weight(1f, fill = false),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (digest.changedFiles.isNotEmpty() || digest.added > 0 || digest.removed > 0) {
                val chipParts = ArrayList<String>(2)
                if (digest.changedFiles.isNotEmpty()) {
                    chipParts += pluralStringResource(R.plurals.turn_digest_files, digest.changedFiles.size, digest.changedFiles.size)
                }
                if (digest.added > 0 || digest.removed > 0) {
                    chipParts += stringResource(R.string.turn_digest_diff_totals, digest.added, digest.removed)
                }
                Text(
                    text = chipParts.joinToString(" · "),
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Icon(
                imageVector = if (expanded) {
                    AragentIcons.Outlined.ExpandLess
                } else {
                    AragentIcons.Outlined.ExpandMore
                },
                contentDescription = stringResource(
                    if (expanded) R.string.tool_collapse_details else R.string.tool_expand_details,
                ),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
            )
        }
        FoldVisibility(visible = expanded) {
            Column(
                modifier = Modifier.fillMaxWidth().padding(top = LocalAragentSpacingTokens.current.xs),
                verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
            ) {
                if (studiedTools.isNotEmpty()) {
                    DigestVerbRow(
                        title = stringResource(R.string.turn_digest_studied),
                        detail = studiedDetail(digest),
                        expanded = expandedCategory == "studied",
                        onClick = { toggleCategory("studied") },
                    )
                }
                if (changedTools.isNotEmpty()) {
                    DigestVerbRow(
                        title = stringResource(R.string.turn_digest_changed),
                        detail = changedDetail(digest),
                        expanded = expandedCategory == "changed",
                        onClick = { toggleCategory("changed") },
                    )
                }
                if (ranTools.isNotEmpty()) {
                    DigestVerbRow(
                        title = stringResource(R.string.turn_digest_ran),
                        detail = ranDetail(digest),
                        expanded = expandedCategory == "ran",
                        onClick = { toggleCategory("ran") },
                    )
                }
                if (codeTools.isNotEmpty()) {
                    DigestVerbRow(
                        title = stringResource(R.string.turn_digest_executed),
                        detail = codeDetail(digest),
                        expanded = expandedCategory == "code",
                        onClick = { toggleCategory("code") },
                    )
                }
                if (digest.errorsFixed > 0) {
                    DigestVerbRow(
                        title = stringResource(
                            if (digest.errorsFixed == 1) {
                                R.string.turn_digest_error_fixed_one
                            } else {
                                R.string.turn_digest_error_fixed_many
                            },
                            digest.errorsFixed,
                        ),
                        detail = "",
                        expanded = expandedCategory == "errors",
                        onClick = { toggleCategory("errors") },
                    )
                }
                if (otherTools.isNotEmpty()) {
                    DigestVerbRow(
                        title = stringResource(R.string.turn_digest_other),
                        detail = pluralStringResource(R.plurals.turn_digest_actions, otherTools.size, otherTools.size),
                        expanded = expandedCategory == "other",
                        onClick = { toggleCategory("other") },
                    )
                }
                val categoryTools = when (expandedCategory) {
                    "studied" -> studiedTools
                    "changed" -> changedTools
                    "ran" -> ranTools
                    "code" -> codeTools
                    "errors" -> errorTools
                    "other" -> otherTools
                    else -> emptyList()
                }
                FoldVisibility(visible = categoryTools.isNotEmpty()) {
                    Column(
                        modifier = Modifier.fillMaxWidth().padding(top = LocalAragentSpacingTokens.current.xs),
                        verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                    ) {
                        toolCardsContent(categoryTools)
                    }
                }
            }
        }
    }
}

@Composable
private fun DigestVerbRow(title: String, detail: String, expanded: Boolean = false, onClick: (() -> Unit)? = null) {
    Row(
        modifier = Modifier.fillMaxWidth().clickable(enabled = onClick != null) { onClick?.invoke() },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
    ) {
        Text(
            text = title,
            style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
            color = MaterialTheme.colorScheme.onSurface,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(0.55f),
        )
        if (detail.isNotEmpty()) {
            Text(
                text = detail,
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(0.45f),
            )
        }
        if (onClick != null) {
            Icon(
                imageVector = if (expanded) {
                    AragentIcons.Outlined.ExpandLess
                } else {
                    AragentIcons.Outlined.ExpandMore
                },
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
            )
        }
    }
}

@Composable
private fun studiedDetail(digest: TurnDigest): String {
    val parts = ArrayList<String>(2)
    if (digest.readCount > 0) {
        parts += pluralStringResource(R.plurals.turn_digest_reads, digest.readCount, digest.readCount)
    }
    if (digest.searchCount > 0) {
        parts += pluralStringResource(R.plurals.turn_digest_searches, digest.searchCount, digest.searchCount)
    }
    return parts.joinToString(" · ")
}

@Composable
private fun changedDetail(digest: TurnDigest): String {
    val files = if (digest.changedFiles.size > 3) {
        digest.changedFiles.take(3).joinToString(", ") + " " +
            stringResource(R.string.turn_digest_more_files, digest.changedFiles.size - 3)
    } else {
        digest.changedFiles.joinToString(", ")
    }
    val totals = stringResource(R.string.turn_digest_diff_totals, digest.added, digest.removed)
    return if (files.isBlank() && digest.added == 0 && digest.removed == 0) "" else if (files.isBlank()) totals else "$files · $totals"
}

@Composable
private fun ranDetail(digest: TurnDigest): String {
    if (digest.bashSucceeded == 0 && digest.bashFailed == 0) return ""
    return if (digest.bashFailed > 0) {
        stringResource(
            R.string.turn_digest_commands_mixed,
            digest.bashSucceeded,
            digest.bashFailed,
        )
    } else {
        stringResource(R.string.turn_digest_commands_ok, digest.bashSucceeded)
    }
}

@Composable
private fun codeDetail(digest: TurnDigest): String {
    if (digest.codeSucceeded == 0 && digest.codeFailed == 0) return ""
    return if (digest.codeFailed > 0) {
        stringResource(
            R.string.turn_digest_commands_mixed,
            digest.codeSucceeded,
            digest.codeFailed,
        )
    } else {
        stringResource(R.string.turn_digest_commands_ok, digest.codeSucceeded)
    }
}
