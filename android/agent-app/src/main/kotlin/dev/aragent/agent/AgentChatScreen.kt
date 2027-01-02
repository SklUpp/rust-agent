package dev.aragent.agent

import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import dev.aragent.core.chatui.decodeChatAttachmentBitmap
import android.provider.OpenableColumns
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.background
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.layout.LazyLayoutCacheWindow
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.Menu
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.Scaffold
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.material3.SmallFloatingActionButton
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.IconButton
import androidx.compose.material3.rememberDrawerState
import androidx.compose.material3.HorizontalDivider
import dev.aragent.core.chatui.DigestToolRow
import dev.aragent.core.chatui.TurnDigestHeaderRow
import dev.aragent.core.chatui.StandaloneToolCard
import kotlinx.coroutines.delay
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.key
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import java.util.Date
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.aragent.core.chatui.AssistantMessageCard
import dev.aragent.core.chatui.ChevronGlyph
import dev.aragent.core.chatui.ChatComposerCore
import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatModelOption
import dev.aragent.core.chatui.ChatSlashCommand
import dev.aragent.core.chatui.chatThinkingMenuLevels
import dev.aragent.core.chatui.effectiveThinkingLevels
import dev.aragent.core.chatui.ContextTurnUsage
import dev.aragent.core.chatui.ContextUsedBreakdown
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import dev.aragent.core.chatui.ContextProviderTotal
import dev.aragent.core.chatui.ContextUsedSnapshot
import dev.aragent.core.chatui.ContextUsedPopup
import dev.aragent.core.chatui.ChatStatusBar
import dev.aragent.core.chatui.ComposerPanel
import dev.aragent.core.chatui.ComposerQueuedPrompt
import dev.aragent.core.chatui.DiffKind
import dev.aragent.core.chatui.DiffLine
import dev.aragent.core.chatui.DiffLinesView
import dev.aragent.core.chatui.SteerMiniBar
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ChatTurnFooter
import dev.aragent.core.ui.AragentMotion
import dev.aragent.core.chatui.LocalOpenChildSession
import dev.aragent.core.chatui.LocalWorkspaceRoot
import dev.aragent.core.chatui.LocalTickerMs
import dev.aragent.core.chatui.MessageMenuActions
import dev.aragent.core.chatui.ModelPickerSheet
import dev.aragent.core.chatui.LocalToolInspectOnToggle
import dev.aragent.core.chatui.LocalToolQuote
import dev.aragent.core.chatui.ToolExecutionCard
import dev.aragent.core.chatui.UserMessageBubble
import dev.aragent.core.diagnostics.DiagLog
import dev.aragent.core.chatui.R as SharedR
import dev.aragent.core.ui.LeftStripe
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.formatCompactCount
import dev.aragent.core.ui.formatContextPercentPrecise
import dev.aragent.core.ui.popupBackdropScrim
import dev.aragent.core.ui.formatRelativeAge
import dev.aragent.core.ui.modelDisplayName
import dev.aragent.core.ui.stripeAwareShape
import dev.aragent.core.chatui.TodoStatusIcon
import androidx.compose.foundation.gestures.scrollBy
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.tnum
import dev.aragent.core.routerui.RouterScreen
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.ErrorStateCard
import dev.aragent.core.ui.rememberClipboardCopy
import dev.aragent.core.ui.rememberReduceMotion
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.first
import dev.aragent.core.ui.AragentDimens
import dev.aragent.core.ui.AragentStripeColors
import dev.aragent.core.ui.LocalBlockMaxHeight
import dev.aragent.core.ui.LocalAragentStripeColors
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.systemFontWeightAdjustment
import androidx.compose.ui.unit.Dp

/** Jump-to-latest pill fade/scale duration (§4: explicit 120ms). */
private const val JUMP_TO_LATEST_ANIMATION_MS = 120

/** Jump-to-latest FAB elevation (wave 3: opaque chip + light shadow). */
private val JUMP_TO_LATEST_FAB_ELEVATION = 4.dp

/** Jump-to-latest pill initial/target scale (§4). */
private const val JUMP_TO_LATEST_SCALE = 0.88f

/** Bottom dock cap (ATT-44 4.2): the priority banner plus the Todo strip
 *  never take the whole feed height, so an open IME cannot squeeze the
 *  feed to 0.dp. */
private val BOTTOM_DOCK_MAX_HEIGHT = 200.dp

private data class RewindModeChoice(val mode: RewindMode, val labelRes: Int)

/** Preview fetch state feeding [rewindConfirmEnabled]. */
internal data class RewindPreviewUi(
    val loading: Boolean,
    val failed: Boolean,
    val present: Boolean,
    val blank: Boolean,
)

/** Rewind confirm gate: blocked while the session is busy; for
 *  file-touching modes also while the preview is loading, failed,
 *  missing, or blank (nothing to apply). ChatOnly needs no preview. */
internal fun rewindConfirmEnabled(
    sessionBusy: Boolean,
    mode: RewindMode,
    preview: RewindPreviewUi,
): Boolean =
    !sessionBusy &&
        (
            mode == RewindMode.ChatOnly ||
                !(preview.loading || preview.failed || !preview.present || preview.blank)
            )

/** Pending-config badge anchor: the stored [anchorTurnId] wins only
 *  while its footer row is still displayed; a stale/missing/blank
 *  anchor falls back to the last visible footer with a real turn id,
 *  so the badges can never be silently dropped. Null when no footer
 *  is displayed. */
internal fun resolveBadgeAnchorTurnId(
    anchorTurnId: String?,
    displayedRows: List<TimelineRow>,
): String? =
    anchorTurnId?.takeIf { anchor ->
        anchor.isNotBlank() &&
            displayedRows.any { it is TimelineRow.TurnFooter && it.summary.turnId == anchor }
    } ?: displayedRows.lastOrNull {
        it is TimelineRow.TurnFooter && it.summary.turnId.isNotBlank()
    }?.let { (it as TimelineRow.TurnFooter).summary.turnId }

private val RewindModeChoices = listOf(
    RewindModeChoice(RewindMode.Both, R.string.rewind_mode_both),
    RewindModeChoice(RewindMode.ChatOnly, R.string.rewind_mode_chat_only),
    RewindModeChoice(RewindMode.FilesOnly, R.string.rewind_mode_files_only),
)

/** Added/removed line counts parsed from a `session.rewind_preview` diff. */
internal data class RewindDiffStats(val added: Int, val removed: Int)

private fun isUnifiedDiffFileHeader(line: String): Boolean =
    line == "---" || line == "+++" || line.startsWith("--- ") || line.startsWith("+++ ")

/** Parse the preview diff into [DiffLinesView] rows: `+++`/`---` file
 *  headers and hunk headers stay context/meta; content rows drop their
 *  leading sign because the view renders it. Blank diff -> no rows.
 *  File headers are only recognized outside a hunk — an in-hunk
 *  removed line whose content starts with `-- ` renders `--- ` and
 *  must stay content. */
internal fun rewindDiffLines(diff: String): List<DiffLine> {
    if (diff.isBlank()) return emptyList()
    var inHunk = false
    return diff.lineSequence().map { raw ->
        val line = raw.trimEnd('\r')
        when {
            line.startsWith("diff --git") -> {
                inHunk = false
                DiffLine(text = line, kind = DiffKind.Context)
            }
            line.startsWith("@@") -> {
                inHunk = true
                DiffLine(text = line, kind = DiffKind.Context)
            }
            !inHunk && isUnifiedDiffFileHeader(line) ->
                DiffLine(text = line, kind = DiffKind.Context)
            line.startsWith("+") -> DiffLine(text = line.substring(1), kind = DiffKind.Added)
            line.startsWith("-") -> DiffLine(text = line.substring(1), kind = DiffKind.Removed)
            line.startsWith(" ") -> DiffLine(text = line.substring(1), kind = DiffKind.Context)
            else -> DiffLine(text = line, kind = DiffKind.Context)
        }
    }.toList()
}

/** Parse +/- stats from the preview diff, excluding `+++`/`---` file
 *  headers (git-diff headers would otherwise count as one added and one
 *  removed line each); headers only count outside a hunk, mirroring
 *  [rewindDiffLines]. */
internal fun rewindDiffStats(diff: String): RewindDiffStats {
    var added = 0
    var removed = 0
    var inHunk = false
    for (raw in diff.lineSequence()) {
        val line = raw.trimEnd('\r')
        when {
            line.startsWith("diff --git") -> inHunk = false
            line.startsWith("@@") -> inHunk = true
            !inHunk && isUnifiedDiffFileHeader(line) -> Unit
            line.startsWith("+") -> added++
            line.startsWith("-") -> removed++
        }
    }
    return RewindDiffStats(added, removed)
}

/** Header label (`+12/-3`) for the preview stats; `≈` marks a truncated
 *  preview, null when there is nothing to show. */
internal fun rewindDiffStatsLabel(stats: RewindDiffStats, truncated: Boolean): String? {
    val parts = ArrayList<String>(2)
    if (stats.added > 0) parts += "+${stats.added}"
    if (stats.removed > 0) parts += "-${stats.removed}"
    val statsText = parts.joinToString("/")
    return when {
        statsText.isNotEmpty() && truncated -> "$statsText ≈"
        statsText.isNotEmpty() -> statsText
        truncated -> "≈"
        else -> null
    }
}

/** Both/FilesOnly require a non-blank preview diff; ChatOnly always works. */
internal fun rewindFilesModeEnabled(mode: RewindMode, diffBlank: Boolean): Boolean =
    mode == RewindMode.ChatOnly || !diffBlank

/** TopBar ctx pill thresholds (owner): amber at 65%, error red at 85%. */
private const val TOPBAR_CONTEXT_WARNING_PERCENT = 65
private const val TOPBAR_CONTEXT_ERROR_PERCENT = 85
private const val TOPBAR_CONTEXT_PERCENT_MAX = 100

/** Fixed top-bar context-pill slot wide enough for the widest
 *  `ctx 100%` label; the pill never collapses, grows, or shifts the
 *  title when the percent changes. */
private val TOPBAR_CONTEXT_PILL_WIDTH = 136.dp

/** Visible pill background is half the 48dp touch target; the
 *  colored context strip fills the background's width by usage
 *  fraction, segmented by context category. */
private val TOPBAR_CONTEXT_PILL_VISUAL_HEIGHT = 24.dp
private val TOPBAR_CONTEXT_MIN_VISIBLE_FILL = 2.dp

/** TopBar scrim below the bar while the feed can scroll back to older
 *  rows: hairline plus a 10dp fade from the theme scrim token. */
private val TOPBAR_SCROLL_SCRIM_HEIGHT = 10.dp

/** Bottom feed scrim above the composer (forward-scroll only). */
private val FEED_BOTTOM_SCRIM_HEIGHT = 10.dp

/** Live session title wins over the app label. */
internal fun topBarTitleText(sessionTitle: String?, appLabel: String): String =
    sessionTitle?.trim()?.takeIf { it.isNotEmpty() } ?: appLabel

/** Top-bar subtitle: the current workspace folder's display name, or
 *  null when no workspace is known (the bar then keeps its one-line
 *  height instead of reserving an empty second line). */
internal fun topBarSubtitleText(workspace: String): String? =
    workspace.trim().takeIf { it.isNotEmpty() }?.let { workspaceDisplayName(it) }

/** Todo items counted as done by the floating bar (completed plus the
 *  terminal skipped/abandoned states it already dimmed as done). */
internal fun todoDoneCount(items: List<TodoUiItem>): Int =
    items.count { it.status == "completed" || it.status == "abandoned" || it.status == "skipped" }

/** Completed/total fraction for the todo progress bar, clamped to
 *  [0,1]; an empty list reads as zero (no bar fill). */
internal fun todoProgressFraction(done: Int, total: Int): Float =
    if (total <= 0) 0f else (done.toFloat() / total.toFloat()).coerceIn(0f, 1f)

/** Stable identity of a todo snapshot: index + status + text, so equal
 *  snapshots key equally across recompositions and any status/content
 *  change produces a new key (the auto-preview trigger). */
internal fun todoItemsChangeKey(items: List<TodoUiItem>): String =
    items.mapIndexed { index, item -> "$index:${item.status}:${item.content}:${item.blocker}" }
        .joinToString("|")

/** Auto-preview decision: only a real change after the first snapshot,
 *  and never over a manual expansion. */
internal fun shouldPreviewTodoChange(
    previousKey: String?,
    newKey: String,
    manuallyExpanded: Boolean,
): Boolean = previousKey != null && previousKey != newKey && !manuallyExpanded

/** How long the todo bar stays in its auto-expanded preview after an
 *  items change before collapsing back to the one-line state. */
private const val TODO_PREVIEW_MS = 2000L

/** Todo expand/collapse animation budget (explicit, §4-style). */
private const val TODO_EXPAND_ANIM_MS = 220

/** Compact confirmation popover anchored under the TopBar action. */
private val COMPACT_CONFIRM_MAX_WIDTH = 280.dp
private val COMPACT_CONFIRM_SHADOW_ELEVATION = 6.dp

@Composable
@Suppress("LongMethod", "CyclomaticComplexMethod", "FunctionNaming")
fun AgentChatScreen(
    viewModel: AgentChatViewModel,
    blockMaxHeight: Dp = AragentDimens.Default.blockMaxHeight,
    /** Overrides the theme's vertical-stripe palette; null keeps the
     *  [AragentTheme] default. Future settings pass their values here. */
    stripeColors: AragentStripeColors? = null,
    /** Appearance theme mode owned by the activity (persisted pref). */
    themeMode: String = "dark",
    onThemeModeChange: (String) -> Unit = {},
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    var modelPickerOpen by rememberSaveable { mutableStateOf(false) }
    var sessionInfoOpen by rememberSaveable { mutableStateOf(false) }
    var sessionInfoSessionId by rememberSaveable { mutableStateOf<String?>(null) }
    // Persist the VM destination across process death (the VM has no
    // SavedStateHandle; rotation already survives via the VM). The
    // restored guard is plain remember, not saveable, so a fresh
    // process always re-applies the saved key once; the VM no-ops
    // when it already holds a non-default destination.
    var savedDestinationKey by rememberSaveable { mutableStateOf<String?>(null) }
    var destinationRestored by remember { mutableStateOf(false) }
    LaunchedEffect(state.destination) {
        if (!destinationRestored) {
            destinationRestored = true
            viewModel.restoreDestination(appDestinationForKey(savedDestinationKey))
        } else {
            savedDestinationKey = appDestinationKey(state.destination)
        }
    }
    val canMutateSession = state.connected &&
        !state.connecting &&
        !state.running &&
        !state.sessionBusy &&
        !state.sessionsLoading
    val copyText = rememberClipboardCopy()
    val snackbarHostState = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()
    val copiedMessage = stringResource(R.string.message_copied)
    val quotedMessage = stringResource(R.string.message_quoted)
    val forkFailed = stringResource(R.string.message_fork_failed)
    val rewindFailed = stringResource(R.string.message_rewind_failed)
    // Pending rewind confirmation target (destructive + irreversible),
    // chosen mode, and bounded file preview for file-restoring modes.
    var rewindTarget by remember { mutableStateOf<ChatMessage?>(null) }
    var rewindMode by remember { mutableStateOf(RewindMode.Both) }
    var rewindPreview by remember { mutableStateOf<RewindPreviewData?>(null) }
    var rewindPreviewLoading by remember { mutableStateOf(false) }
    var rewindPreviewFailed by remember { mutableStateOf(false) }
    // Preview depends only on the target, not on the files-mode choice:
    // Both and FilesOnly share the same file diff, so toggling between
    // them reuses the loaded preview instead of re-issuing the RPC.
    LaunchedEffect(rewindTarget) {
        val target = rewindTarget
        if (target == null) return@LaunchedEffect
        rewindPreviewLoading = true
        rewindPreviewFailed = false
        val preview = runCatching { viewModel.rewindPreviewFromMessage(target) }
            .onFailure { failure ->
                if (failure is CancellationException) throw failure
            }
            .getOrNull()
        rewindPreview = preview
        rewindPreviewLoading = false
        rewindPreviewFailed = preview == null
        if (preview != null && preview.diff.isBlank() && rewindMode != RewindMode.ChatOnly) {
            rewindMode = RewindMode.ChatOnly
        }
    }
    val menuActions = remember(
        scope,
        copyText,
        copiedMessage,
        quotedMessage,
        forkFailed,
        rewindFailed,
    ) {
        MessageMenuActions(
            onCopy = { clipboardText ->
                copyText(clipboardText) { snackbarHostState.showSnackbar(copiedMessage) }
            },
            onFork = { message ->
                viewModel.forkFromMessage(message, onFailure = {
                    scope.launch {
                        snackbarHostState.showSnackbar(forkFailed)
                    }
                })
            },
            onQuote = { message ->
                viewModel.quoteMessage(message)
                scope.launch {
                    snackbarHostState.showSnackbar(quotedMessage)
                }
            },
            onRewind = { message ->
                rewindMode = RewindMode.Both
                rewindPreview = null
                rewindPreviewFailed = false
                rewindTarget = message
            },
        )
    }
    rewindTarget?.let { target ->
        val rewindDiffBlank = rewindPreview?.diff?.isBlank() == true
        AlertDialog(
            onDismissRequest = { rewindTarget = null },
            title = { Text(stringResource(R.string.message_rewind_title)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = stringResource(
                            when (rewindMode) {
                                RewindMode.Both -> R.string.message_rewind_message
                                RewindMode.ChatOnly -> R.string.message_rewind_chat_only_message
                                RewindMode.FilesOnly -> R.string.message_rewind_files_only_message
                            },
                        ),
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    RewindModeChoices.forEach { option ->
                        val selected = rewindMode == option.mode
                        val modeIcon = when (option.mode) {
                            RewindMode.Both -> AragentIcons.Outlined.SwapHorizontal
                            RewindMode.ChatOnly -> AragentIcons.AutoMirrored.Outlined.Chat
                            RewindMode.FilesOnly -> AragentIcons.Outlined.Description
                        }
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
                                .clip(MaterialTheme.shapes.small)
                                .selectable(
                                    selected = selected,
                                    enabled = rewindFilesModeEnabled(option.mode, rewindDiffBlank),
                                    role = Role.RadioButton,
                                    onClick = { rewindMode = option.mode },
                                ),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(
                                imageVector = if (selected) {
                                    AragentIcons.Outlined.CheckBoxChecked
                                } else {
                                    AragentIcons.Outlined.CheckBoxOutline
                                },
                                contentDescription = null,
                                tint = if (selected) {
                                    MaterialTheme.colorScheme.primary
                                } else {
                                    MaterialTheme.colorScheme.onSurfaceVariant
                                },
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                            )
                            Icon(
                                imageVector = modeIcon,
                                contentDescription = null,
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                            )
                            Text(
                                text = stringResource(option.labelRes),
                                style = MaterialTheme.typography.bodyMedium,
                            )
                        }
                    }
                    if (rewindMode != RewindMode.ChatOnly) {
                        when {
                            rewindPreviewLoading -> Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                CircularProgressIndicator(
                                    modifier = Modifier.size(16.dp),
                                    strokeWidth = 2.dp,
                                )
                                Text(
                                    text = stringResource(R.string.rewind_preview_loading),
                                    style = MaterialTheme.typography.bodySmall,
                                )
                            }
                            rewindPreviewFailed -> Text(
                                text = stringResource(R.string.rewind_preview_failed),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.error,
                            )
                            rewindPreview != null -> {
                                val preview = rewindPreview!!
                                val stats = remember(preview.diff) {
                                    rewindDiffStats(preview.diff)
                                }
                                val statsLabel = rewindDiffStatsLabel(stats, preview.truncated)
                                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                    if (statsLabel != null) {
                                        Text(
                                            text = statsLabel,
                                            style = MaterialTheme.typography.labelMedium,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                    }
                                    if (preview.diff.isBlank()) {
                                        Text(
                                            text = stringResource(R.string.rewind_preview_empty),
                                            style = MaterialTheme.typography.bodySmall,
                                        )
                                    } else {
                                        val diffLines = remember(preview.diff) {
                                            rewindDiffLines(preview.diff)
                                        }
                                        Column(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .heightIn(max = 180.dp)
                                                .verticalScroll(rememberScrollState()),
                                        ) {
                                            DiffLinesView(
                                                lines = diffLines,
                                                foldContext = false,
                                            )
                                        }
                                    }
                                    if (preview.skippedNestedRepos.isNotEmpty()) {
                                        Text(
                                            text = stringResource(
                                                R.string.rewind_skipped_nested_repos,
                                                preview.skippedNestedRepos.joinToString(", "),
                                            ),
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.error,
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            },
            confirmButton = {
                IconButton(
                    enabled = rewindConfirmEnabled(
                        sessionBusy = state.sessionBusy,
                        mode = rewindMode,
                        preview = RewindPreviewUi(
                            loading = rewindPreviewLoading,
                            failed = rewindPreviewFailed,
                            present = rewindPreview != null,
                            blank = rewindDiffBlank,
                        ),
                    ),
                    onClick = {
                        val mode = rewindMode
                        rewindTarget = null
                        viewModel.rewindFromMessage(
                            target,
                            mode,
                            onFailure = {
                                scope.launch {
                                    snackbarHostState.showSnackbar(rewindFailed)
                                }
                            },
                        )
                    },
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.Check,
                        contentDescription = stringResource(R.string.message_rewind_confirm),
                    )
                }
            },
            dismissButton = {
                IconButton(onClick = { rewindTarget = null }) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = stringResource(R.string.cancel),
                    )
                }
            },
        )
    }
    val modelPillText = if (state.model.isBlank()) {
        stringResource(R.string.model_select_placeholder)
    } else {
        state.model
    }
    val statusKind = chatStatusKindFor(state)
    val drawerState = rememberDrawerState(initialValue = DrawerValue.Closed)
    val resolvedStripeColors = stripeColors ?: LocalAragentStripeColors.current
    CompositionLocalProvider(
        LocalBlockMaxHeight provides blockMaxHeight,
        LocalAragentStripeColors provides resolvedStripeColors,
    ) {
    ModalNavigationDrawer(
        drawerState = drawerState,
        scrimColor = popupBackdropScrim(
            background = MaterialTheme.colorScheme.background,
            scrim = MaterialTheme.colorScheme.scrim,
        ),
        gesturesEnabled = state.destination != AppDestination.Providers &&
            state.destination != AppDestination.Diagnostics &&
            state.destination != AppDestination.Files &&
            state.destination != AppDestination.Mcp &&
            !state.connecting,
        drawerContent = {
            AgentSidebar(
                state = state,
                canMutateSession = canMutateSession,
                themeMode = themeMode,
                onThemeModeChange = onThemeModeChange,
                onSessions = {
                    scope.launch {
                        drawerState.close()
                        viewModel.openSessions()
                    }
                },
                onProviders = {
                    scope.launch {
                        drawerState.close()
                        viewModel.openProviders()
                    }
                },
                onDiagnostics = {
                    scope.launch {
                        drawerState.close()
                        viewModel.openDiagnostics()
                    }
                },
                onFiles = {
                    scope.launch {
                        drawerState.close()
                        viewModel.openFiles()
                    }
                },
                onMcp = {
                    scope.launch {
                        drawerState.close()
                        viewModel.openMcp()
                    }
                },
                onNewSession = {
                    scope.launch {
                        drawerState.close()
                        viewModel.newSession()
                    }
                },
                onOpenRecentSession = { session ->
                    scope.launch {
                        drawerState.close()
                        if (session.id != state.sessionId) {
                            viewModel.openSession(session.id)
                        }
                    }
                },
                onOpenSessionInfo = { session ->
                    sessionInfoSessionId = session.id
                    sessionInfoOpen = true
                },
            )
        },
    ) {
        Scaffold(
            snackbarHost = { SnackbarHost(hostState = snackbarHostState) },
        ) { padding ->
        BackHandler(
            enabled = state.destination == AppDestination.Providers ||
                state.destination == AppDestination.Diagnostics ||
                state.destination == AppDestination.Files ||
                state.destination == AppDestination.Mcp ||
                state.drillStack.isNotEmpty(),
        ) {
            if (state.destination == AppDestination.Files) {
                viewModel.closeFiles()
            } else if (state.drillStack.isNotEmpty()) {
                viewModel.closeDrillIn()
            } else when (state.destination) {
                AppDestination.Providers -> viewModel.closeProviders()
                AppDestination.Diagnostics -> viewModel.closeDiagnostics()
                AppDestination.Mcp -> viewModel.closeMcp()
                else -> Unit
            }
        }
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .consumeWindowInsets(padding)
                .imePadding(),
        ) {
            if (state.destination == AppDestination.Files) {
                AgentFilesScreen(
                    rootDir = viewModel.workspaceDirectory(),
                    mutationsAllowed = workspaceMutationsAllowed(state.running, state.sessionBusy),
                    onBack = viewModel::closeFiles,
                    modifier = Modifier.fillMaxSize(),
                )
            } else if (state.destination == AppDestination.Diagnostics) {
                Column(modifier = Modifier.fillMaxSize()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
                            .padding(horizontal = LocalAragentSpacingTokens.current.xs),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        TextButton(
                            onClick = viewModel::closeDiagnostics,
                            modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                                contentDescription = null,
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                            )
                            Text(
                                text = stringResource(R.string.back),
                                modifier = Modifier.padding(start = LocalAragentSpacingTokens.current.xs),
                            )
                        }
                        Text(
                            text = stringResource(R.string.diagnostics_title),
                            style = MaterialTheme.typography.titleMedium,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    }
                    AgentDiagnosticsScreen(
                        activeModel = state.model,
                        modifier = Modifier.weight(1f).fillMaxWidth(),
                    )
                }
            } else if (state.destination == AppDestination.Mcp) {
                Column(modifier = Modifier.fillMaxSize()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
                            .padding(horizontal = LocalAragentSpacingTokens.current.xs),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        TextButton(
                            onClick = viewModel::closeMcp,
                            modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                                contentDescription = null,
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                            )
                            Text(
                                text = stringResource(R.string.back),
                                modifier = Modifier.padding(start = LocalAragentSpacingTokens.current.xs),
                            )
                        }
                        Text(
                            text = stringResource(R.string.mcp_title),
                            style = MaterialTheme.typography.titleMedium,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    }
                    AgentMcpScreen(
                        state = state.mcpUiState,
                        onRefresh = viewModel::refreshMcp,
                        onRefreshServer = viewModel::refreshMcpServer,
                        onSetEnabled = viewModel::setMcpEnabled,
                        onTrust = viewModel::trustMcp,
                        modifier = Modifier.weight(1f).fillMaxWidth(),
                    )
                }
            } else if (state.destination == AppDestination.Providers) {
                Column(modifier = Modifier.fillMaxSize()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
                            .padding(horizontal = LocalAragentSpacingTokens.current.xs),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        TextButton(
                            onClick = viewModel::closeProviders,
                            modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                                contentDescription = null,
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                            )
                            Text(
                                text = stringResource(R.string.back),
                                modifier = Modifier.padding(start = LocalAragentSpacingTokens.current.xs),
                            )
                        }
                        Text(
                            text = stringResource(R.string.providers_title),
                            style = MaterialTheme.typography.titleMedium,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    }
                    var managementKey by remember { mutableStateOf<String?>(null) }
                    LaunchedEffect(state.destination, state.router.status, state.connected, state.connecting) {
                        // Secret read is suspending and runs off the main
                        // thread inside the runtime. Keep the last loaded
                        // key until the refresh lands: RouterScreen only
                        // sends it with the initial/reload WebView loads,
                        // so an empty-key first frame would bake in
                        // unauthenticated headers.
                        managementKey = viewModel.providerManagementSecret()
                    }
                    val loadedManagementKey = managementKey
                    if (loadedManagementKey != null) {
                        RouterScreen(
                            state = state.router,
                            managementKey = loadedManagementKey,
                            onStart = viewModel::startRouter,
                            onStop = viewModel::stopRouter,
                            onRefresh = viewModel::refreshRouterStatus,
                            onDismissError = viewModel::dismissRouterError,
                            onSaveOpenCodeKey = viewModel::saveOpenCodeKey,
                            onClearOpenCodeKey = viewModel::clearOpenCodeKey,
                            modifier = Modifier.weight(1f).fillMaxWidth(),
                        )
                    } else {
                        val loadingDescription = stringResource(
                            R.string.providers_loading_content_description,
                        )
                        Box(
                            modifier = Modifier.weight(1f).fillMaxWidth(),
                            contentAlignment = Alignment.Center,
                        ) {
                            CircularProgressIndicator(
                                modifier = Modifier.semantics {
                                    contentDescription = loadingDescription
                                },
                            )
                        }
                    }
                }
            } else {
                when {
                    state.connecting -> Box(
                        modifier = Modifier.fillMaxSize(),
                        contentAlignment = Alignment.Center,
                    ) {
                        val connectingDescription = stringResource(
                            R.string.connecting_content_description,
                        )
                        Column(horizontalAlignment = Alignment.CenterHorizontally) {
                            CircularProgressIndicator(
                                modifier = Modifier
                                    .size(LocalAragentSpacingTokens.current.xxl)
                                    .semantics { contentDescription = connectingDescription },
                            )
                            Text(
                                text = stringResource(R.string.connecting_text),
                                modifier = Modifier.padding(top = LocalAragentSpacingTokens.current.md),
                            )
                        }
                    }
                    else -> CompositionLocalProvider(
                        LocalToolQuote provides { text ->
                            viewModel.quoteMessageText(text)
                            scope.launch {
                                snackbarHostState.showSnackbar(quotedMessage)
                            }
                        },
                    ) {
                        ChatContent(
                        state = state,
                        viewModel = viewModel,
                        menuActions = menuActions,
                        onOpenSidebar = {
                            scope.launch { drawerState.open() }
                        },
                        onOpenModelPicker = { modelPickerOpen = true },
                        onOpenSessionInfo = {
                            sessionInfoSessionId = null
                            sessionInfoOpen = true
                        },
                        otherSheetOpen = modelPickerOpen || sessionInfoOpen,
                        statusBar = {
                            val statusModelOption = state.modelOptions.firstOrNull { option ->
                                option.modelId == state.model ||
                                    option.label == state.model ||
                                    "${option.provider}/${option.modelId}" == state.model
                            }
                            Column(modifier = Modifier.fillMaxWidth()) {
                                ChatStatusBar(
                                    model = modelPillText,
                                    statusKind = statusKind,
                                    onModelClick = if (state.connected && !state.connecting) {
                                        { modelPickerOpen = true }
                                    } else {
                                        null
                                    },
                                    permissionMode = state.permissionMode,
                                    thinkingLevel = state.thinkingLevel,
                                    thinkingLevels = chatThinkingMenuLevels(
                                        modelReasoning = statusModelOption?.reasoning,
                                        declaredLevels = statusModelOption?.effectiveThinkingLevels().orEmpty(),
                                        customThinkingLevel = state.customThinkingLevel,
                                    ),
                                    customThinkingLevel = state.customThinkingLevel?.takeIf {
                                        statusModelOption?.reasoning != false
                                    },
                                    onPermissionModeChange = viewModel::selectPermissionMode,
                                    onThinkingLevelChange = viewModel::selectThinkingLevel,
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            }
                        },
                        )
                    }
                }
            }
        }
        if (state.destination == AppDestination.Sessions) {
            SessionsSheet(
                state = state,
                viewModel = viewModel,
                onOpenSessionInfo = { session ->
                    // Info opens above the sessions sheet; dismissing it
                    // returns to the sessions list, not the chat.
                    sessionInfoSessionId = session.id
                    sessionInfoOpen = true
                },
            )
        }
        if (sessionInfoOpen) {
            SessionInfoSheet(
                state = state,
                onDismiss = {
                    sessionInfoOpen = false
                    sessionInfoSessionId = null
                },
                session = sessionInfoSessionId?.let { id ->
                    state.sessions.firstOrNull { it.id == id }
                },
            )
        }
        if (modelPickerOpen) {
            ModelPickerSheet(
                models = if (state.modelOptions.isNotEmpty()) {
                    state.modelOptions
                } else {
                    state.models.map { id ->
                        ChatModelOption(
                            provider = "",
                            modelId = id,
                            displayName = "",
                        )
                    }
                },
                currentModel = state.model.takeIf { it.isNotBlank() },
                thinkingLevel = state.thinkingLevel,
                customThinkingLevel = state.customThinkingLevel,
                onThinkingLevelChange = viewModel::selectThinkingLevel,
                loading = state.modelsLoading,
                onRefresh = viewModel::refreshModels,
                onSelect = { option ->
                    viewModel.selectModel(option.modelId)
                    modelPickerOpen = false
                },
                onOpenRouter = null,
                onDismiss = { modelPickerOpen = false },
            )
        }
        }
    }
    }
}

@Composable
internal fun sessionContextLabel(state: AgentChatUiState): String {
    val workspace = state.sessionInfo.workspace.trim()
    if (workspace.isNotEmpty()) return workspaceDisplayName(workspace)
    val sessionId = state.sessionId?.takeIf { it.isNotBlank() }
    return if (sessionId == null) {
        stringResource(R.string.context_no_session)
    } else {
        stringResource(R.string.context_session, shortSessionId(sessionId))
    }
}

@Composable
internal fun agentStatusLabel(state: AgentChatUiState): String {
    return when {
        state.running -> stringResource(R.string.status_running)
        state.connecting -> stringResource(R.string.status_connecting)
        !state.connected -> stringResource(R.string.status_disconnected)
        else -> when (state.phase) {
            UiPhase.Starting -> stringResource(R.string.status_starting)
            UiPhase.Ready -> stringResource(R.string.status_ready)
            UiPhase.Thinking -> stringResource(R.string.status_thinking)
            UiPhase.Completed -> stringResource(R.string.status_completed)
            UiPhase.Cancelled -> stringResource(R.string.status_cancelled)
            UiPhase.Error -> stringResource(R.string.status_error)
            UiPhase.Connecting -> stringResource(R.string.status_connecting)
            UiPhase.Disconnected -> stringResource(R.string.status_disconnected)
        }
    }
}

/** Tri-state vision check; an absent model option permits images. */
private fun ChatModelOption?.supportsImagesOrNullModelPermit(): Boolean =
    this == null || supportsVision

/** Top-bar context pill: a 24dp visible capsule inside the 48dp touch
 *  target, filled by a segmented strip in the category colors up to the
 *  used fraction of the context window. Segment widths are derived from
 *  the approximate breakdown slice fractions; the percent label stays
 *  centered over the strip. */
@Composable
@Suppress("FunctionNaming", "LongParameterList")
private fun TopBarContextPill(
    ctxText: String,
    ctxColor: Color,
    ctxFraction: Float,
    breakdown: ContextBreakdown?,
    description: String,
    onClickLabel: String,
    onClick: () -> Unit,
) {
    val fillFraction = ctxFraction.coerceIn(0f, 1f)
    val slices = remember(breakdown) {
        breakdown?.let(::contextBreakdownSlices).orEmpty()
    }
    Box(
        modifier = Modifier
            .width(TOPBAR_CONTEXT_PILL_WIDTH)
            .height(LocalAragentDimensTokens.current.touchTarget)
            .clip(CircleShape)
            .clickable(
                role = Role.Button,
                onClickLabel = onClickLabel,
                onClick = onClick,
            )
            .semantics { contentDescription = description },
        contentAlignment = Alignment.Center,
    ) {
        BoxWithConstraints(
            modifier = Modifier
                .fillMaxWidth()
                .height(TOPBAR_CONTEXT_PILL_VISUAL_HEIGHT)
                .clip(CircleShape)
                .background(MaterialTheme.colorScheme.surfaceContainerHigh),
        ) {
            TopBarContextFill(
                fillFraction = fillFraction,
                maxWidth = maxWidth,
                ctxColor = ctxColor,
                slices = slices,
            )
            Text(
                text = ctxText,
                style = MaterialTheme.typography.labelSmall.tnum,
                color = MaterialTheme.colorScheme.onSurface,
                maxLines = 1,
                modifier = Modifier.align(Alignment.Center),
            )
        }
    }
}

@Composable
@Suppress("FunctionNaming", "LongParameterList")
private fun TopBarContextFill(
    fillFraction: Float,
    maxWidth: Dp,
    ctxColor: Color,
    slices: List<ContextBreakdownSlice>,
) {
    if (fillFraction <= 0f) return
    val fillWidth = (maxWidth * fillFraction)
        .coerceAtLeast(TOPBAR_CONTEXT_MIN_VISIBLE_FILL)
        .coerceAtMost(maxWidth)
    Row(
        modifier = Modifier
            .width(fillWidth)
            .fillMaxHeight(),
    ) {
        if (slices.isEmpty()) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(ctxColor),
            )
        } else {
            slices.forEach { slice ->
                Box(
                    modifier = Modifier
                        .weight(slice.fraction)
                        .fillMaxHeight()
                        .background(contextBreakdownColor(slice.category)),
                )
            }
        }
    }
}

private const val MILLIS_PER_SECOND = 1_000L

/** Ceil-remaining seconds for the retry-wait countdown; 0 once elapsed.
 *  Pure so the countdown label is testable without Compose. */
internal fun retryWaitRemainingSeconds(remainingMs: Long): Long =
    if (remainingMs <= 0L) 0L else (remainingMs + MILLIS_PER_SECOND - 1L) / MILLIS_PER_SECOND

/**
 * Compact ephemeral retry status above the composer status row:
 * refresh icon + retry attempt and clock icon + seconds remaining
 * (bare numbers, tnum); the full wording lives in the description.
 */
@Composable
private fun retryWaitStatusRow(
    wait: UiRetryWait,
    modifier: Modifier = Modifier,
) {
    var nowMs by remember(wait.deadlineMs) { mutableStateOf(System.currentTimeMillis()) }
    LaunchedEffect(wait.deadlineMs) {
        while (true) {
            val current = System.currentTimeMillis()
            nowMs = current
            val remaining = wait.deadlineMs - current
            if (remaining <= 0L) break
            delay(minOf(1_000L, remaining))
        }
    }
    val secondsLeft = retryWaitRemainingSeconds(wait.deadlineMs - nowMs)
    val statusColors = LocalStatusColors.current
    val description = stringResource(
        R.string.retry_wait_description,
        wait.attempt,
        secondsLeft,
        wait.reason,
    )
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(
                horizontal = LocalAragentSpacingTokens.current.lg,
                vertical = LocalAragentSpacingTokens.current.xxs,
            )
            .semantics(mergeDescendants = true) { contentDescription = description },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
    ) {
        Icon(
            imageVector = AragentIcons.Outlined.Refresh,
            contentDescription = null,
            tint = statusColors.warning,
            modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
        )
        Text(
            text = wait.attempt.toString(),
            style = MaterialTheme.typography.labelSmall.tnum,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            softWrap = false,
        )
        Icon(
            imageVector = AragentIcons.Outlined.Clock,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
        )
        Text(
            text = secondsLeft.toString(),
            style = MaterialTheme.typography.labelSmall.tnum,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            softWrap = false,
        )
    }
}

@Composable
private fun ChatContent(
    state: AgentChatUiState,
    viewModel: AgentChatViewModel,
    menuActions: MessageMenuActions,
    onOpenSidebar: () -> Unit,
    statusBar: @Composable () -> Unit,
    onOpenModelPicker: () -> Unit = {},
    onOpenSessionInfo: () -> Unit = {},
    otherSheetOpen: Boolean = false,
) {
    val listState = rememberLazyListState()
    val reduceMotion = rememberReduceMotion()
    // Context Used popup and compact confirmation stay hoisted per
    // session so neither resets on unrelated recomposition.
    var contextUsedExpanded by remember(state.sessionId) { mutableStateOf(false) }
    var compactConfirmVisible by remember(state.sessionId) { mutableStateOf(false) }
    val keyboardController = LocalSoftwareKeyboardController.current
    val context = LocalContext.current
    val attachScope = rememberCoroutineScope()
    var dismissedCompactionWarnKey by remember(state.sessionId) { mutableStateOf<String?>(null) }
    var dismissedCompactionFeedbackKey by remember(state.sessionId) { mutableStateOf<String?>(null) }
    val currentModelForPicker = state.modelOptions.firstOrNull {
        it.modelId == state.model || it.label == state.model || "${it.provider}/${it.modelId}" == state.model
    }
    val modelSupportsImagesForPicker = currentModelForPicker.supportsImagesOrNullModelPermit()
    val pickImage = rememberLauncherForActivityResult(
        ActivityResultContracts.GetContent(),
    ) { uri ->
        if (uri != null) {
            attachScope.launch {
                val meta = withContext(Dispatchers.IO) { readPickedMeta(context, uri) }
                if (meta != null) {
                    viewModel.addPickedAttachmentStream(
                        meta,
                        canAcceptImages = modelSupportsImagesForPicker,
                    ) {
                        context.contentResolver.openInputStream(uri)
                    }
                } else {
                    viewModel.reportAttachmentError("could not read the selected image")
                }
            }
        }
    }
    val pickFile = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocument(),
    ) { uri ->
        if (uri != null) {
            attachScope.launch {
                val meta = withContext(Dispatchers.IO) { readPickedMeta(context, uri) }
                if (meta != null) {
                    viewModel.addPickedAttachmentStream(
                        meta,
                        canAcceptImages = modelSupportsImagesForPicker,
                    ) {
                        context.contentResolver.openInputStream(uri)
                    }
                } else {
                    viewModel.reportAttachmentError("could not read the selected file")
                }
            }
        }
    }
    val feedProjector = remember { TimelineProjector() }
    val feed = remember(state.timeline, state.running, state.turnSummaries) {
        feedProjector.projectFeed(state.timeline, state.running, state.turnSummaries)
    }
    val turns = feed.turns
    val turnRows = feed.rows
    // Turn boundary: every turn after the first opens with its user
    // bubble, so those row keys get the larger top gap.
    val turnStartRowKeys = remember(turns) {
        turns.drop(1).mapNotNull { it.userMessage?.id }.toSet()
    }
    // Digest expansion hoisted here (flat rows): collapsed by
    // default, per session. [expandedDigestKeys] holds turnKeys
    // whose tool rows are in the feed; [openToolIds] remembers
    // children the user opened so a run growing a second tool
    // keeps the first card open (forced-open seed for the card).
    var expandedDigestKeys by rememberSaveable(
        state.sessionId,
        stateSaver = listSaver<Set<String>, String>(save = { it.toList() }, restore = { it.toSet() }),
    ) { mutableStateOf(emptySet()) }
    var openToolIds by rememberSaveable(
        state.sessionId,
        stateSaver = listSaver<Set<String>, String>(save = { it.toList() }, restore = { it.toSet() }),
    ) { mutableStateOf(emptySet()) }
    // FoldedApprovalRow scroll-link: tap resolves the approval's call_id
    // to its timeline tool row, expands the owning digest, and scrolls
    // there once the expanded row is composed.
    var pendingApprovalScroll by remember(state.sessionId) {
        mutableStateOf<ApprovalScrollTarget?>(null)
    }
    val visibleRows = remember(turnRows, expandedDigestKeys) {
        turnRows.visibleDigestRows(expandedDigestKeys)
    }
    val displayedRows = visibleRows
    // Pending-config badges anchor under their originating turn
    // footer in chat order (stored anchor, else the last footer).
    val badgeAnchorTurnId = resolveBadgeAnchorTurnId(
        anchorTurnId = state.configPending.anchorTurnId,
        displayedRows = displayedRows,
    )
    // Group lookup for the single continuous digest stripe:
    // per-run tools (active color + last segment) by turnKey.
    val digestHeadByKey = remember(turnRows) {
        turnRows.filterIsInstance<TimelineRow.TurnDigestHeader>().associateBy { it.turnKey }
    }
    // Follow-scroll revision: derived from timeline data only, so
    // expand/collapse row-count changes never retrigger the snap
    // to the newest end (see the revision effect below).
    val dataRevision = remember(state.timeline, state.running, state.turnSummaries) {
        timelineDataRevision(state.timeline, state.running, state.turnSummaries)
    }
    val density = LocalDensity.current
    val configuration = LocalConfiguration.current
    val imeInsets = WindowInsets.ime
    var imeVisible by remember { mutableStateOf(false) }
    LaunchedEffect(imeInsets, density) {
        snapshotFlow { imeInsets.getBottom(density) > 0 }.collect { imeVisible = it }
    }
    val bottomHysteresisPx = remember(density) {
        with(density) { FOLLOW_BOTTOM_HYSTERESIS_DP.dp.toPx() }
    }
    val fabThresholdPx = remember(density, configuration.screenHeightDp) {
        val base = with(density) { JUMP_TO_LATEST_THRESHOLD_DP.dp.toPx() }
        val screenHeight = with(density) { configuration.screenHeightDp.dp.toPx() }
        scrollFabThresholdPx(baseThresholdPx = base, viewportHeightPx = screenHeight)
    }
    // Explicit auto-follow state machine (design doc §2): PINNED_FOLLOW
    // tracks the newest end through content growth and viewport resizes;
    // only real user intent leaves it (upward drag in nestedScroll below).
    // The state settles once when scrolling stops: back to pinned within
    // the bottom hysteresis band or at the end, otherwise to inspection.
    // Send, FAB tap, and session open pin explicitly. Content growth and
    // structural revisions never unpin.
    var followState by rememberSaveable(state.sessionId) { mutableStateOf(FollowState.PINNED_FOLLOW) }
    var followDetachedFromBottom by rememberSaveable(state.sessionId) { mutableStateOf(false) }
    fun logFollowTransition(from: FollowState, to: FollowState, reason: String) {
        if (from == to) return
        val info = listState.layoutInfo
        val firstVisible = info.visibleItemsInfo.firstOrNull()
        DiagLog.i(
            "scroll",
            "follow_transition",
            "follow state transition",
            mapOf(
                "from" to from.name,
                "to" to to.name,
                "reason" to reason,
                "firstVisible" to (firstVisible?.index ?: -1),
                "offset" to (firstVisible?.offset ?: 0),
                "viewportHeight" to (info.viewportEndOffset - info.viewportStartOffset),
            ),
        )
    }
    val framePhase = buildString {
        if (state.running) append("streaming|")
        if (imeVisible) append("ime_visible|")
        append("visible_rows=").append(visibleRows.size)
        if (expandedDigestKeys.isNotEmpty()) append("|expanding")
    }
    DisposableEffect(framePhase) {
        FrameMetricsMonitor.currentPhase = framePhase
        onDispose { FrameMetricsMonitor.currentPhase = "idle" }
    }
    var showJumpToLatest by remember(state.sessionId) { mutableStateOf(false) }
    val hapticFeedback = LocalHapticFeedback.current
    var workingSinceMs by remember(state.sessionId) { mutableStateOf<Long?>(null) }
    LaunchedEffect(state.running, state.phase) {
        if (state.running) {
            if (workingSinceMs == null) workingSinceMs = System.currentTimeMillis()
        } else {
            if (shouldPlayCompletionHaptic(workingSinceMs, System.currentTimeMillis())) {
                hapticFeedback.performHapticFeedback(HapticFeedbackType.TextHandleMove)
            }
            workingSinceMs = null
        }
    }
    // Programmatic-scroll guard for the follow machine: follow/jump/send
    // scrolls set this so their own emissions never read as user intent.
    // Reference-counted: the send animation overlaps the collector's
    // follow scroll, and a plain boolean would be cleared by whichever
    // finisher runs first while the other scroll is still in flight
    // (RevScrollVmA pass-2 blocker).
    val programmaticScrollGuard = remember { ProgrammaticScrollGuard() }
    val scrollToApprovalCall: (String) -> Unit = { callId ->
        val target = resolveApprovalScrollTarget(turnRows, callId)
        if (target != null) {
            if (target.digestTurnKey != null && target.digestTurnKey !in expandedDigestKeys) {
                expandedDigestKeys = expandedDigestKeys + target.digestTurnKey
            }
            pendingApprovalScroll = target
            val next = resolveFollowState(followState, gestureUp = true)
            if (next != followState) {
                logFollowTransition(followState, next, "approval_scroll")
                followState = next
            }
        }
    }
    LaunchedEffect(pendingApprovalScroll, displayedRows) {
        val target = pendingApprovalScroll ?: return@LaunchedEffect
        val index = displayedRows.indexOfFirst { it.key == target.rowKey }
        if (index < 0) {
            pendingApprovalScroll = null
            return@LaunchedEffect
        }
        try {
            programmaticScrollGuard.withProgrammaticScroll {
                if (reduceMotion) {
                    listState.scrollToItem(index)
                } else {
                    listState.animateScrollToItem(index)
                }
            }
        } catch (cancelled: CancellationException) {
            // User drag/FAB interrupt cancels only the animation while
            // this effect stays active: drop the stale target so a later
            // rows change cannot yank the user back. Rows-change
            // cancellation makes the job inactive, so rethrow without
            // clearing and the restarted effect retries.
            if (isActive) {
                pendingApprovalScroll = null
            }
            throw cancelled
        }
        pendingApprovalScroll = null
    }
    // Real user drag toward history (positive nested-scroll delta) records
    // detachment without changing state; content growth and viewport
    // resizes never reach nestedScroll.
    val followNestedScrollConnection = remember(listState, state.sessionId) {
        object : NestedScrollConnection {
            override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset {
                if (
                    source == NestedScrollSource.UserInput &&
                    available.y > 0f &&
                    !programmaticScrollGuard.isProgrammatic
                ) {
                    followDetachedFromBottom = FollowScrollMachineState(
                        followState = followState,
                        detachedFromBottom = followDetachedFromBottom,
                    ).onGestureUp().detachedFromBottom
                }
                return Offset.Zero
            }
        }
    }
    // Follow snap on DATA revision, not row count: expansion and
    // collapse change the visible row count without touching the
    // timeline, so they never reach this effect. Reset per session
    // (null = no baseline yet; the session-open pin below scrolls).
    // The revision itself excludes turn-end flips (see
    // timelineDataRevision), and the running gate keeps idle-time
    // revision changes (late summary, finalized-append sync) from
    // snapping: the end only follows an active turn or explicit pin.
    var prevDataRevision by remember(state.sessionId) { mutableStateOf<Long?>(null) }
    val currentFollowState by rememberUpdatedState(followState)
    val runningNow by rememberUpdatedState(state.running)
    LaunchedEffect(dataRevision) {
        val prev = prevDataRevision
        prevDataRevision = dataRevision
        if (
            shouldSnapFollowOnRevision(
                prevRevision = prev,
                newRevision = dataRevision,
                followState = currentFollowState,
                running = runningNow,
                programmaticScroll = programmaticScrollGuard.isProgrammatic,
            ) &&
            listState.layoutInfo.totalItemsCount > 0
        ) {
            val lastIndex = listState.layoutInfo.totalItemsCount - 1
            programmaticScrollGuard.withProgrammaticScroll {
                listState.scrollToItem(lastIndex, Int.MAX_VALUE)
            }
        }
    }
    // Forward layout: rows are chronological, newest last. Keyed by
    // session too: the scroll states above are recreated per session
    // via remember(sessionId), but listState persists across switches
    // (ChatContent stays composed) — without the session key this
    // collector would keep writing the OLD state instances while the
    // UI reads the new ones.
    LaunchedEffect(listState, state.sessionId) {
        snapshotFlow {
            val info = listState.layoutInfo
            val lastVisible = info.visibleItemsInfo.lastOrNull()
            val avgSize = if (info.visibleItemsInfo.isEmpty()) {
                1f
            } else {
                info.visibleItemsInfo.map { it.size }.average().toFloat().coerceAtLeast(1f)
            }
            val unseenCount = if (lastVisible == null) {
                0
            } else {
                (info.totalItemsCount - (lastVisible.index + 1)).coerceAtLeast(0)
            }
            val unseenBelowHeightPx = unseenCount * avgSize
            val lastVisibleBottomPx = lastVisible?.let { it.offset + it.size } ?: 0
            FeedLayoutSnapshot(
                totalItemsCount = info.totalItemsCount,
                distanceFromEndPx = if (lastVisible == null) {
                    Float.MAX_VALUE
                } else {
                    distanceFromEndPx(
                        viewportEndOffset = info.viewportEndOffset,
                        lastVisibleBottomPx = lastVisibleBottomPx,
                        unseenBelowHeightPx = unseenBelowHeightPx,
                    )
                },
                viewportEndOffset = info.viewportEndOffset,
                viewportHeightPx = info.viewportEndOffset - info.viewportStartOffset,
                isScrollInProgress = listState.isScrollInProgress,
                atContentEnd = info.totalItemsCount > 0 && !listState.canScrollForward,
                isProgrammaticScroll = programmaticScrollGuard.isProgrammatic,
            )
        }.collect { snapshot ->
            val machine = FollowScrollMachineState(
                followState = followState,
                detachedFromBottom = followDetachedFromBottom,
            ).onLayoutFrame(
                isScrollInProgress = snapshot.isScrollInProgress,
                isProgrammaticScroll = snapshot.isProgrammaticScroll,
                atContentEnd = snapshot.atContentEnd,
                distanceFromEndPx = snapshot.distanceFromEndPx,
                bottomHysteresisPx = bottomHysteresisPx,
            )
            followDetachedFromBottom = machine.detachedFromBottom
            val nextFollowState = machine.followState
            if (nextFollowState != followState) {
                val reason = when {
                    nextFollowState == FollowState.USER_INTERACTING -> "scroll_interact"
                    nextFollowState == FollowState.PINNED_FOLLOW && snapshot.atContentEnd -> "at_end"
                    nextFollowState == FollowState.PINNED_FOLLOW -> "stick_enter"
                    else -> "scroll"
                }
                logFollowTransition(followState, nextFollowState, reason)
                followState = nextFollowState
            }
            showJumpToLatest = shouldShowJumpToLatest(
                followState = nextFollowState,
                distanceFromEndPx = snapshot.distanceFromEndPx,
                // Plan 3.1: beyond 240dp or one physical screen
                // (LocalConfiguration.screenHeightDp), whichever is smaller.
                thresholdPx = fabThresholdPx,
                totalItemsCount = snapshot.totalItemsCount,
                isScrollInProgress = snapshot.isScrollInProgress,
                previouslyShown = showJumpToLatest,
            )
        }
    }
    // Session open/switch: listState persists (unkeyed) while the follow
    // machine resets per session. Pin the newest end explicitly (forward
    // layout: last index with a max offset lands flush at the end).
    LaunchedEffect(listState, state.sessionId) {
        snapshotFlow { listState.layoutInfo.totalItemsCount }.first { it > 0 }
        val pinned = resolveFollowState(followState, explicitPin = true)
        if (pinned != followState) logFollowTransition(followState, pinned, "session_open")
        followState = pinned
        followDetachedFromBottom = false
        val lastIndex = (listState.layoutInfo.totalItemsCount - 1).coerceAtLeast(0)
        programmaticScrollGuard.withProgrammaticScroll {
            listState.scrollToItem(lastIndex, Int.MAX_VALUE)
        }
    }
    // While PINNED_FOLLOW, keep the newest end at the viewport end with
    // instant scrollBy on layout deltas (never an animated scroll per
    // chunk): growth of the content end and a shrunk viewport (IME)
    // both push the end below the fold; the delta is clamped to the
    // remaining distance so it never overshoots the end.
    LaunchedEffect(listState, state.sessionId) {
        var previousContentEndPx: Float? = null
        var previousViewportEndOffset: Int? = null
        snapshotFlow {
            val info = listState.layoutInfo
            val lastVisible = info.visibleItemsInfo.lastOrNull()
            val avgSize = if (info.visibleItemsInfo.isEmpty()) {
                1f
            } else {
                info.visibleItemsInfo.map { it.size }.average().toFloat().coerceAtLeast(1f)
            }
            val unseenCount = if (lastVisible == null) {
                0
            } else {
                (info.totalItemsCount - (lastVisible.index + 1)).coerceAtLeast(0)
            }
            val unseenBelowHeightPx = unseenCount * avgSize
            val lastVisibleBottomPx = lastVisible?.let { it.offset + it.size } ?: 0
            PinLayoutSnapshot(
                contentEndPx = lastVisibleBottomPx + unseenBelowHeightPx,
                lastVisibleBottomPx = lastVisibleBottomPx,
                unseenBelowHeightPx = unseenBelowHeightPx,
                viewportEndOffset = info.viewportEndOffset,
                isScrollInProgress = listState.isScrollInProgress,
                isProgrammaticScroll = programmaticScrollGuard.isProgrammatic,
                totalItemsCount = info.totalItemsCount,
            )
        }.collect { layout ->
            val prevEnd = previousContentEndPx
            val prevViewport = previousViewportEndOffset
            previousContentEndPx = layout.contentEndPx
            previousViewportEndOffset = layout.viewportEndOffset
            if (followState != FollowState.PINNED_FOLLOW) return@collect
            if (layout.totalItemsCount <= 0) return@collect
            if (layout.isProgrammaticScroll || layout.isScrollInProgress) return@collect
            if (prevEnd == null || prevViewport == null) return@collect
            val growth = (layout.contentEndPx - prevEnd).coerceAtLeast(0f)
            val viewportShrink = (prevViewport - layout.viewportEndOffset).coerceAtLeast(0).toFloat()
            val rawDelta = growth + viewportShrink
            if (rawDelta <= 0f) return@collect
            val distance = distanceFromEndPx(
                viewportEndOffset = layout.viewportEndOffset,
                lastVisibleBottomPx = layout.lastVisibleBottomPx,
                unseenBelowHeightPx = layout.unseenBelowHeightPx,
            )
            val delta = minOf(rawDelta, distance)
            if (delta > 0f) {
                programmaticScrollGuard.withProgrammaticScroll {
                    listState.scrollBy(delta)
                }
            }
        }
    }
    val emptyLabel = stringResource(R.string.chat_empty_state)
    val connectionLostTitle = stringResource(R.string.connection_lost_title)
    val serverUnreachable = stringResource(R.string.server_unreachable)
    val retryLabel = stringResource(R.string.retry)
    val placeholder = when {
        state.model.isBlank() -> stringResource(R.string.composer_placeholder_no_model)
        state.running -> stringResource(R.string.composer_placeholder_follow_up)
        else -> stringResource(R.string.composer_placeholder_message)
    }
    Column(modifier = Modifier.fillMaxSize()) {
        val error = state.error
        if (!state.connected && !state.connecting) {
            ErrorStateCard(
                title = connectionLostTitle,
                message = error ?: serverUnreachable,
                actionLabel = retryLabel,
                onAction = viewModel::reconnect,
                actionIcon = AragentIcons.Outlined.Refresh,
                modifier = Modifier.padding(
                    horizontal = LocalAragentSpacingTokens.current.sm,
                    vertical = LocalAragentSpacingTokens.current.dense,
                ),
            )
        }
        val appLabel = remember(context) {
            context.applicationInfo.loadLabel(context.packageManager).toString()
        }
        val topBarTitle = topBarTitleText(
            sessionTitle = state.sessions.firstOrNull { it.id == state.sessionId }?.title,
            appLabel = appLabel,
        )
        val contextUsedBreakdown = remember(state.contextBreakdown) {
            state.contextBreakdown?.let {
                ContextUsedBreakdown(
                    system = it.system,
                    tools = it.tools,
                    conversation = it.conversation,
                    toolResults = it.toolResults,
                    summary = it.summary,
                )
            }
        }
        val displayedTurnSummaries = remember(feed.turns) {
            feed.turns.mapNotNull { it.summary }.associateBy { it.turnId }
        }
        val contextUsedTurnUsages = remember(state.turnSummaries, displayedTurnSummaries) {
            state.turnSummaries.map { summary ->
                val displayed = displayedTurnSummaries[summary.turnId]
                ContextTurnUsage(
                    turnId = summary.turnId,
                    startedAt = summary.startedAt ?: 0L,
                    inputTokens = summary.tokensIn,
                    outputTokens = summary.tokensOut,
                    // Cache read is a property of the last request of the
                    // turn; the engine turn summary is a cross-step sum and
                    // must never feed the UI.
                    cacheReadTokens = displayed?.cacheRead,
                )
            }
        }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(MaterialTheme.colorScheme.surface)
                .padding(horizontal = LocalAragentSpacingTokens.current.xxs, vertical = LocalAragentSpacingTokens.current.xxs),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = { keyboardController?.hide(); onOpenSidebar() }) {
                Icon(
                    imageVector = AragentIcons.Outlined.Menu,
                    contentDescription = stringResource(R.string.open_menu),
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                )
            }
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = topBarTitle,
                    style = MaterialTheme.typography.titleMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                val topBarSubtitle = topBarSubtitleText(state.sessionInfo.workspace)
                if (topBarSubtitle != null) {
                    Text(
                        text = topBarSubtitle,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            // Shell+Tokens (owner): ctx pill lives here, not in the
            // status bar. Amber at the warning threshold, error red
            // at the error threshold.
            val ctxBreakdown = state.contextBreakdown
            val ctxWindow = state.contextWindowTokens
                ?: currentModelForPicker?.contextWindow?.takeIf { it > 0L }
            // Derive percent from the latest recorded prompt tokens whenever
            // a window is known: the stored percent can lag behind the
            // end-of-turn token refresh (e.g. context-less final reply), so
            // warning color and visibility must follow the fresh numerator.
            val ctxPercent = if (ctxWindow != null && ctxWindow > 0L && state.contextUsedTokens > 0L) {
                ((state.contextUsedTokens.coerceAtMost(ctxWindow) * TOPBAR_CONTEXT_PERCENT_MAX +
                    ctxWindow / 2L) / ctxWindow).toInt().coerceIn(0, TOPBAR_CONTEXT_PERCENT_MAX)
            } else {
                state.contextPercent
            }
            if (ctxPercent != null) {
                val ctxColor = when {
                    ctxPercent >= TOPBAR_CONTEXT_ERROR_PERCENT -> MaterialTheme.colorScheme.error
                    ctxPercent >= TOPBAR_CONTEXT_WARNING_PERCENT -> LocalStatusColors.current.warning
                    else -> MaterialTheme.colorScheme.onSurfaceVariant
                }
                val ctxFraction = if (ctxWindow != null && ctxWindow > 0L) {
                    (state.contextUsedTokens.toDouble() / ctxWindow.toDouble())
                        .toFloat()
                        .coerceIn(0f, 1f)
                } else {
                    (ctxPercent / TOPBAR_CONTEXT_PERCENT_MAX.toFloat()).coerceIn(0f, 1f)
                }
                val ctxDescription = stringResource(R.string.context_warn_info_description)
                val ctxBreakdownDescription = if (ctxBreakdown != null) {
                    contextBreakdownDescription(ctxBreakdown)
                } else {
                    null
                }
                val ctxFullDescription = if (ctxBreakdownDescription != null) {
                    "$ctxDescription $ctxBreakdownDescription"
                } else {
                    ctxDescription
                }
                // Shared percent label: non-zero usage rounding to
                // an integer 0 reads as "ctx <1%", never a raw 0%.
                val ctxText = stringResource(
                    R.string.chat_status_context,
                    formatContextPercentPrecise(
                        ctxPercent,
                        state.contextUsedTokens,
                        ctxWindow,
                    ),
                )
                TopBarContextPill(
                    ctxText = ctxText,
                    ctxColor = ctxColor,
                    ctxFraction = ctxFraction,
                    breakdown = ctxBreakdown,
                    description = ctxFullDescription,
                    onClickLabel = ctxDescription,
                    onClick = { contextUsedExpanded = true },
                )
            }
            if (state.connected && state.sessionId != null) {
                val compactDescription = stringResource(R.string.context_compact_action)
                Box {
                    // Tonal circle inside the fixed 48dp IconButton
                    // slot: same painted size as the composer chips,
                    // so the button keeps its touch target and the
                    // top-bar layout never shifts.
                    IconButton(
                        onClick = { compactConfirmVisible = true },
                        enabled = canRequestManualCompaction(state),
                        modifier = Modifier
                            .size(LocalAragentDimensTokens.current.touchTarget)
                            .clip(CircleShape),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(32.dp)
                                .background(MaterialTheme.colorScheme.surfaceContainerHigh, CircleShape),
                            contentAlignment = Alignment.Center,
                        ) {
                            if (state.compactionInFlight) {
                                CircularProgressIndicator(
                                    modifier = Modifier
                                        .size(LocalAragentDimensTokens.current.iconSmMd)
                                        .semantics { contentDescription = compactDescription },
                                    strokeWidth = 2.dp,
                                )
                            } else {
                                Icon(
                                    imageVector = AragentIcons.Outlined.ServerStack,
                                    contentDescription = compactDescription,
                                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                                )
                            }
                        }
                    }
                    if (compactConfirmVisible) {
                        val compactScrim = popupBackdropScrim(
                            background = MaterialTheme.colorScheme.background,
                            scrim = MaterialTheme.colorScheme.scrim,
                        )
                        val compactTopInset =
                            WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
                        Dialog(
                            onDismissRequest = { compactConfirmVisible = false },
                            properties = DialogProperties(
                                usePlatformDefaultWidth = false,
                                decorFitsSystemWindows = false,
                            ),
                        ) {
                            Box(
                                modifier = Modifier
                                    .fillMaxSize()
                                    .background(compactScrim)
                                    .clickable(
                                        interactionSource = remember { MutableInteractionSource() },
                                        indication = null,
                                    ) { compactConfirmVisible = false },
                            ) {
                                Surface(
                                    modifier = Modifier
                                        .align(Alignment.TopEnd)
                                        .padding(
                                            top = compactTopInset + 56.dp,
                                            end = LocalAragentSpacingTokens.current.md,
                                        )
                                        .clickable(
                                            interactionSource = remember { MutableInteractionSource() },
                                            indication = null,
                                        ) { }
                                        .widthIn(max = COMPACT_CONFIRM_MAX_WIDTH),
                                shape = MaterialTheme.shapes.medium,
                                color = MaterialTheme.colorScheme.surfaceContainerHigh,
                                shadowElevation = COMPACT_CONFIRM_SHADOW_ELEVATION,
                            ) {
                                Column(
                                    modifier = Modifier.padding(LocalAragentSpacingTokens.current.md),
                                    verticalArrangement = Arrangement.spacedBy(
                                        LocalAragentSpacingTokens.current.sm,
                                    ),
                                ) {
                                    Text(
                                        text = stringResource(R.string.context_compact_confirm_title),
                                        style = MaterialTheme.typography.titleSmall,
                                        color = MaterialTheme.colorScheme.onSurface,
                                    )
                                    Text(
                                        text = stringResource(R.string.context_compact_confirm_message),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                    state.contextPercent?.let { currentPercent ->
                                        val currentUsed = state.contextUsedTokens.coerceAtLeast(0L)
                                        val currentWindow = state.contextWindowTokens
                                            ?: currentModelForPicker?.contextWindow?.takeIf { it > 0L }
                                        Text(
                                            text = stringResource(
                                                R.string.context_compact_confirm_current,
                                                formatContextPercentPrecise(
                                                    currentPercent,
                                                    currentUsed,
                                                    currentWindow,
                                                ),
                                                formatCompactCount(currentUsed),
                                            ),
                                            style = MaterialTheme.typography.bodySmall.tnum,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                    }
                                    Row(
                                        modifier = Modifier.fillMaxWidth(),
                                        horizontalArrangement = Arrangement.End,
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        TextButton(
                                            onClick = { compactConfirmVisible = false },
                                            modifier = Modifier.heightIn(
                                                min = LocalAragentDimensTokens.current.touchTarget,
                                            ),
                                        ) {
                                            Text(
                                                text = stringResource(
                                                    R.string.context_compact_confirm_cancel,
                                                ),
                                            )
                                        }
                                        TextButton(
                                            onClick = {
                                                compactConfirmVisible = false
                                                viewModel.compactContext()
                                            },
                                            modifier = Modifier.heightIn(
                                                min = LocalAragentDimensTokens.current.touchTarget,
                                            ),
                                        ) {
                                            Text(
                                                text = stringResource(
                                                    R.string.context_compact_confirm_action,
                                                ),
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
        }
        HorizontalDivider(
            modifier = Modifier.fillMaxWidth(),
            thickness = 1.dp,
            color = MaterialTheme.colorScheme.outlineVariant.compositeOver(
                MaterialTheme.colorScheme.surface,
            ),
        )
        Box(modifier = Modifier.fillMaxWidth()) {
            ContextUsedPopup(
                expanded = contextUsedExpanded,
                onDismissRequest = { contextUsedExpanded = false },
                snapshot = ContextUsedSnapshot(
                    breakdown = contextUsedBreakdown,
                    turnUsages = contextUsedTurnUsages,
                    providerTotal = state.contextUsedTokens.takeIf { it > 0L }?.let {
                        ContextProviderTotal(tokens = it, percent = state.contextPercent)
                    },
                ),
            )
        }
        val drillTop = state.drillStack.lastOrNull()
        if (drillTop != null) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(MaterialTheme.colorScheme.surfaceVariant)
                    .padding(
                        horizontal = LocalAragentSpacingTokens.current.sm,
                        vertical = LocalAragentSpacingTokens.current.xxs,
                    ),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(onClick = viewModel::closeDrillIn) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                        contentDescription = stringResource(R.string.drill_back),
                    )
                }
                Text(
                    text = stringResource(
                        R.string.drill_parent_plaque,
                        drillTop.roleLabel,
                        drillTop.childId.removePrefix("s-sub-").take(8),
                    ),
                    style = MaterialTheme.typography.labelMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        val todoItems = remember(state.timeline) { latestTodoItems(state.timeline) }
        Column(modifier = Modifier.weight(1f).fillMaxWidth()) {
            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            // Fold compensation lives nowhere in the feed (design doc
            // §1): toggles only flip state, rows keep key identity.
            CompositionLocalProvider(
                LocalWorkspaceRoot provides state.sessionInfo.workspace,
                LocalTickerMs provides viewModel.tickerMs,
                LocalOpenChildSession provides viewModel::openChildSession,
                // ATT-24 wave 1.2: tool expand/collapse pins the feed to
                // USER_INSPECTING before the flip so the pin effect can
                // never yank the viewport during the toggle (PLAN 1.2,
                // no expand jump).
                LocalToolInspectOnToggle provides {
                    if (followState != FollowState.USER_INSPECTING) {
                        logFollowTransition(
                            followState,
                            FollowState.USER_INSPECTING,
                            "tool_toggle",
                        )
                        followState = FollowState.USER_INSPECTING
                    }
                    followDetachedFromBottom = true
                },
            ) {
            val feedCacheWindow = remember {
                LazyLayoutCacheWindow(aheadFraction = 0.5f, behindFraction = 0.2f)
            }
            LazyColumn(
                state = listState,
                cacheWindow = feedCacheWindow,
                // Chronological feed (design doc §1): oldest first,
                // newest last. The pin effect keeps PINNED_FOLLOW at
                // the content end with instant scrollBy.
                reverseLayout = false,
                modifier = Modifier
                    .fillMaxSize()
                    .nestedScroll(followNestedScrollConnection),
                // Fixed small bottom margin only (no large empty gap above
                // the composer) and independent of the overlay pill state:
                // toggling contentPadding when the pill appears changes
                // viewport/content height and loops (~56dp two-position
                // scroll oscillation). The pill stays an overlay in the Box
                // above and never resizes the list.
                contentPadding = PaddingValues(
                    start = LocalAragentSpacingTokens.current.sm,
                    end = LocalAragentSpacingTokens.current.sm,
                    top = LocalAragentSpacingTokens.current.sm,
                    bottom = LocalAragentSpacingTokens.current.md,
                ),
            ) {
                if (turnRows.isEmpty()) {
                    item(key = "empty-state", contentType = "empty") {
                        val resources = LocalContext.current.resources
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(top = LocalAragentSpacingTokens.current.xxl),
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
                        ) {
                            Icon(
                                imageVector = AragentIcons.Outlined.AutoAwesome,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconLg),
                            )
                            Text(
                                text = emptyLabel,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            val recentSessions = remember(state.sessions) {
                                state.sessions
                                    .sortedByDescending { it.lastActivityAt ?: 0L }
                                    .take(3)
                            }
                            if (recentSessions.isNotEmpty()) {
                                Text(
                                    text = stringResource(R.string.recent_sessions_title),
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.md),
                                )
                            }
                            recentSessions.forEach { session ->
                                val workspace = session.workspace.trim()
                                val workspaceName = workspaceDisplayName(workspace)
                                val explicitTitle = session.title.trim()
                                val recentTitle = explicitTitle.ifBlank {
                                    workspaceName.ifBlank { shortSessionId(session.id) }
                                }
                                val recentMeta = listOfNotNull(
                                    workspaceName.takeIf {
                                        it.isNotBlank() && explicitTitle.isNotBlank()
                                    },
                                    modelDisplayName(session.model.trim()).takeIf { it.isNotBlank() },
                                    formatRelativeAge(
                                        resources,
                                        session.lastActivityAt ?: session.createdAt,
                                    ),
                                ).joinToString(" · ")
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clip(MaterialTheme.shapes.small)
                                        .background(MaterialTheme.colorScheme.surfaceContainer)
                                        .heightIn(min = LocalAragentDimensTokens.current.touchTarget)
                                        .clickable { viewModel.openSession(session.id) }
                                        .padding(
                                            horizontal = LocalAragentSpacingTokens.current.md,
                                            vertical = LocalAragentSpacingTokens.current.xs,
                                        ),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text(
                                            text = recentTitle,
                                            style = MaterialTheme.typography.bodyMedium,
                                            color = MaterialTheme.colorScheme.onSurface,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                        if (recentMeta.isNotBlank()) {
                                            Text(
                                                text = recentMeta,
                                                style = MaterialTheme.typography.labelSmall.tnum,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                        }
                                    }
                                    Icon(
                                        imageVector = AragentIcons.Outlined.ChevronRight,
                                        contentDescription = null,
                                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                                    )
                                }
                            }
                        }
                    }
                }
                itemsIndexed(
                    displayedRows,
                    key = { _, row -> row.key },
                    contentType = { _, row ->
                        when (row) {
                            is TimelineRow.Entry -> when (val entry = row.entry) {
                                is ChatTimelineItem.Message -> when {
                                    entry.message.role in NOTICE_ROLES -> "notice"
                                    entry.message.role == "user" -> "user"
                                    row.thinkingParts.isNotEmpty() -> "thinking"
                                    else -> "assistant"
                                }
                                is ChatTimelineItem.Tool -> "tool"
                                is ChatTimelineItem.BashResult -> "entry"
                            }
                            is TimelineRow.TurnDigestHeader -> "digest-header"
                            is TimelineRow.DigestTool -> "digest-tool"
                            is TimelineRow.TurnFooter -> "footer"
                            is TimelineRow.ModelDivider -> "model-divider"
                        }
                    },
                ) { index, row ->
                    val previousRow = displayedRows.getOrNull(index - 1)
                    val groupKey = row.digestGroupKey()
                    val sameDigestGroup = previousRow != null &&
                        groupKey != null &&
                        groupKey == previousRow.digestGroupKey()
                    val isTurnStart = row is TimelineRow.Entry && row.key in turnStartRowKeys
                    // Top inset keys only off the PREVIOUS row: keying
                    // off this row's own expansion made its header jump
                    // by (sm - xs) on every toggle. The air under an
                    // expanded predecessor comes from its own body.
                    val rowModifier = when {
                        previousRow == null -> Modifier
                        sameDigestGroup -> {
                            val previousExpanded = previousRow.isExpandedDigestRow(
                                openToolIds,
                                expandedDigestKeys,
                            )
                            Modifier.padding(
                                top = if (previousExpanded) {
                                    LocalAragentSpacingTokens.current.sm
                                } else {
                                    LocalAragentSpacingTokens.current.xxs
                                },
                            )
                        }
                        isTurnStart ->
                            Modifier.padding(top = LocalAragentSpacingTokens.current.sm)
                        else -> Modifier.padding(top = LocalAragentSpacingTokens.current.xs)
                    }
                    val animatedRowModifier = if (reduceMotion) {
                        rowModifier
                    } else {
                        rowModifier.animateItem(
                            fadeInSpec = tween(
                                durationMillis = AragentMotion.SHORT2_MS,
                                easing = AragentMotion.emphDecel,
                            ),
                            placementSpec = null,
                            fadeOutSpec = null,
                        )
                    }
                    Column(modifier = animatedRowModifier) {
                    // No horizontal line between turns (owner instruction);
                    // the isTurnStart top inset above is the only separation.
                    when (row) {
                        is TimelineRow.Entry -> when (val entry = row.entry) {
                            is ChatTimelineItem.Message -> TimelineMessage(
                                message = entry.message,
                                menuActions = menuActions,
                                thinkingParts = row.thinkingParts,
                            )
                            is ChatTimelineItem.Tool -> StandaloneToolCard(
                                tool = entry.tool,
                                forcedExpandedToolIds = openToolIds,
                                onExpansionChange = { toolId, open ->
                                    openToolIds = if (open) openToolIds + toolId else openToolIds - toolId
                                    // Pre-seed branch B: while this card
                                    // is open, a second tool arriving
                                    // opens the list with it still open;
                                    // closing removes the pre-seed so
                                    // the future header starts collapsed.
                                    expandedDigestKeys = if (open) {
                                        if (toolId in expandedDigestKeys) expandedDigestKeys else expandedDigestKeys + toolId
                                    } else {
                                        expandedDigestKeys - toolId
                                    }
                                },
                            )
                            is ChatTimelineItem.BashResult -> Unit
                        }
                        is TimelineRow.TurnDigestHeader -> TurnDigestHeaderRow(
                            tools = row.tools,
                            expanded = row.turnKey in expandedDigestKeys,
                            onToggle = {
                                hapticFeedback.performHapticFeedback(HapticFeedbackType.Confirm)
                                expandedDigestKeys = if (row.turnKey in expandedDigestKeys) {
                                    expandedDigestKeys - row.turnKey
                                } else {
                                    expandedDigestKeys + row.turnKey
                                }
                            },
                        )
                        is TimelineRow.DigestTool -> DigestToolRow(
                            tool = row.tool,
                            forcedExpandedToolIds = openToolIds,
                            groupRunning = digestHeadByKey[row.turnKey]?.tools?.any { it.running }
                                ?: row.tool.running,
                            isLastInGroup = digestHeadByKey[row.turnKey]?.tools?.lastOrNull()?.id == row.tool.id,
                            groupToolCount = digestHeadByKey[row.turnKey]?.tools?.size ?: 0,
                            onCollapseGroup = {
                                hapticFeedback.performHapticFeedback(HapticFeedbackType.Confirm)
                                expandedDigestKeys = expandedDigestKeys - row.turnKey
                                val groupToolIds = digestHeadByKey[row.turnKey]?.tools?.map { it.id }.orEmpty()
                                openToolIds = openToolIds - groupToolIds.toSet()
                            },
                            onExpansionChange = { toolId, open ->
                                // Mount reports (wasOpen == open) only
                                // sync the set; a real toggle arms nothing.
                                openToolIds = if (open) openToolIds + toolId else openToolIds - toolId
                                if (open && row.turnKey !in expandedDigestKeys) {
                                    expandedDigestKeys = expandedDigestKeys + row.turnKey
                                }
                            },
                        )
                        is TimelineRow.TurnFooter -> {
                            Column {
                                ChatTurnFooter(summary = row.summary)
                                if (row.summary.turnId == badgeAnchorTurnId &&
                                    !state.configPending.isEmpty
                                ) {
                                    ConfigPendingBadgesBlock(badges = state.configPending)
                                }
                            }
                        }
                        is TimelineRow.ModelDivider -> ModelChangeDivider(model = row.model)
                    }
                    }
                }
                // Fallback only while no footer row exists yet to
                // anchor under; once one appears the badge moves
                // under that footer in chat order.
                if (!state.configPending.isEmpty && badgeAnchorTurnId == null) {
                    item(key = "config-pending-badges", contentType = "config-pending") {
                        ConfigPendingBadgesBlock(badges = state.configPending)
                    }
                }
            }
            }
            // TopBar scrim appears only once the feed can scroll back to
            // older rows (10dp fade below the always-opaque top-bar divider).
            if (listState.canScrollBackward) {
                Box(
                    modifier = Modifier
                        .align(Alignment.TopCenter)
                        .fillMaxWidth()
                        .height(TOPBAR_SCROLL_SCRIM_HEIGHT)
                        .background(
                            Brush.verticalGradient(
                                colors = listOf(
                                    MaterialTheme.colorScheme.scrim.copy(
                                        alpha = AragentAlpha.alpha45,
                                    ),
                                    Color.Transparent,
                                ),
                            ),
                        ),
                )
            }
            // Draw-only bottom scrim while forward content exists.
            if (listState.canScrollForward) {
                Box(
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .fillMaxWidth()
                        .height(FEED_BOTTOM_SCRIM_HEIGHT)
                        .background(
                            Brush.verticalGradient(
                                colors = listOf(
                                    Color.Transparent,
                                    MaterialTheme.colorScheme.scrim.copy(
                                        alpha = AragentAlpha.alpha45,
                                    ),
                                ),
                            ),
                        ),
                )
            }
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .padding(bottom = LocalAragentSpacingTokens.current.sm),
            ) {
            val jumpToLatestMs = if (reduceMotion) 0 else JUMP_TO_LATEST_ANIMATION_MS
            AnimatedVisibility(
                visible = showJumpToLatest && turnRows.isNotEmpty(),
                enter = fadeIn(tween(jumpToLatestMs)) +
                    scaleIn(tween(jumpToLatestMs), initialScale = JUMP_TO_LATEST_SCALE),
                exit = fadeOut(tween(jumpToLatestMs)) +
                    scaleOut(tween(jumpToLatestMs), targetScale = JUMP_TO_LATEST_SCALE),
            ) {
                SmallFloatingActionButton(
                    shape = CircleShape,
                    modifier = Modifier
                        .minimumInteractiveComponentSize()
                        .shadow(JUMP_TO_LATEST_FAB_ELEVATION, CircleShape)
                        .size(36.dp)
                        .border(1.dp, MaterialTheme.colorScheme.outlineVariant, CircleShape),
                    containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                    contentColor = MaterialTheme.colorScheme.onSurface,
                    onClick = {
                        val pinned = resolveFollowState(followState, explicitPin = true)
                        if (pinned != followState) logFollowTransition(followState, pinned, "jump_to_latest")
                        followState = pinned
                        followDetachedFromBottom = false
                        if (displayedRows.isNotEmpty()) {
                            val lastIndex = displayedRows.lastIndex
                            attachScope.launch {
                                programmaticScrollGuard.withProgrammaticScroll {
                                    if (reduceMotion) {
                                        listState.scrollToItem(lastIndex, Int.MAX_VALUE)
                                    } else {
                                        listState.animateScrollToItem(lastIndex, Int.MAX_VALUE)
                                    }
                                }
                            }
                        }
                    },
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.ArrowDownToLine,
                        contentDescription = stringResource(SharedR.string.jump_to_latest),
                    )
                }
            }
            }
            }
        }
        // Bottom dock (ATT-44 4.2): banners, steer prompts and status
            // rows ride a slot attached above the editor inside
            // ComposerPanel; AnimatedVisibility there hides the slot
            // downward at the input boundary.
            var statusInterruptedDismissed by remember(
                state.sessionId,
                state.sessionInfo.interruptedCalls,
                state.sessionInfo.interruptedTurns,
            ) {
                mutableStateOf(false)
            }
            LaunchedEffect(state.sessionId, state.contextPercent) {
                val percent = state.contextPercent
                if (percent == null || !shouldShowCompactionBanner(percent)) {
                    dismissedCompactionWarnKey = null
                }
            }
            LaunchedEffect(state.sessionId, state.compactionFeedback) {
                if (state.compactionFeedback == null) {
                    dismissedCompactionFeedbackKey = null
                }
            }
            val statusDockVisible = state.queuedPrompts.isNotEmpty() ||
                (state.retryWait != null && state.running && !state.cancelling) ||
                (state.running &&
                    todoItems.any {
                        it.status == "in_progress" || it.status == "pending" ||
                            it.status == "blocked"
                    } &&
                    !todoItems.all {
                        it.status == "completed" || it.status == "abandoned" ||
                            it.status == "skipped"
                    }) ||
                ((state.connected || state.connecting) && error != null) ||
                state.sessionInfo.corrupt ||
                state.rateLimitDeadlineMs != null ||
                ((state.sessionInfo.interruptedCalls > 0 || state.sessionInfo.interruptedTurns > 0) &&
                    !statusInterruptedDismissed) ||
                state.hookWarnings.isNotEmpty() || state.hookPendingNextSession ||
                (state.contextPercent?.let { percent ->
                    shouldShowCompactionBanner(percent) &&
                        dismissedCompactionWarnKey != "warn:$percent"
                } == true) ||
                (state.compactionFeedback?.let { feedback ->
                    dismissedCompactionFeedbackKey != "${feedback.tokensBefore}:${feedback.tokensAfter}"
                } == true)
            val statusDockContent: @Composable () -> Unit = {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = BOTTOM_DOCK_MAX_HEIGHT)
                    // Dock-capped scroll (review P2): expanded Todo plus a
                    // priority banner can exceed 200dp; scroll instead of
                    // clipping the banner's action buttons.
                    .verticalScroll(rememberScrollState()),
            ) {
                    val hasActiveTodo = todoItems.any {
                                it.status == "in_progress" || it.status == "pending" || it.status == "blocked"
        }
        val allTodoDone = todoItems.isNotEmpty() && todoItems.all {
            it.status == "completed" || it.status == "abandoned" || it.status == "skipped"
        }
        // Bottom-dock priority (ATT-44 4.2): at most one priority
        // banner renders at a time (error > corrupt > rate limit >
        // interrupted > hook warnings > context warning > compaction
        // feedback); the Todo strip stays independent of the priority.
        val errorBannerVisible = (state.connected || state.connecting) && error != null
        val corruptBannerVisible = state.sessionInfo.corrupt && !errorBannerVisible
        val rateLimitBannerVisible = state.rateLimitDeadlineMs != null &&
            !errorBannerVisible && !corruptBannerVisible
        val interruptedBannerVisible =
            (state.sessionInfo.interruptedCalls > 0 || state.sessionInfo.interruptedTurns > 0) &&
                !statusInterruptedDismissed && !errorBannerVisible && !corruptBannerVisible &&
                !rateLimitBannerVisible
        val hookBannerVisible =
            (state.hookWarnings.isNotEmpty() || state.hookPendingNextSession) &&
                !errorBannerVisible && !corruptBannerVisible && !rateLimitBannerVisible &&
                !interruptedBannerVisible
        val contextWarnBannerVisible =
            state.contextPercent?.let { percent ->
                shouldShowCompactionBanner(percent) &&
                    dismissedCompactionWarnKey != "warn:$percent"
            } == true &&
                !errorBannerVisible && !corruptBannerVisible && !rateLimitBannerVisible &&
                !interruptedBannerVisible && !hookBannerVisible
        val compactionFeedbackBannerVisible =
            state.compactionFeedback?.let { feedback ->
                dismissedCompactionFeedbackKey != "${feedback.tokensBefore}:${feedback.tokensAfter}"
            } == true &&
                !errorBannerVisible && !corruptBannerVisible && !rateLimitBannerVisible &&
                !interruptedBannerVisible && !hookBannerVisible && !contextWarnBannerVisible
        val retryWait = state.retryWait
        if (retryWait != null && state.running && !state.cancelling) {
            retryWaitStatusRow(wait = retryWait)
        }
        SteerMiniBar(
            prompts = state.queuedPrompts.map {
                ComposerQueuedPrompt(promptId = it.promptId, text = it.text)
            },
            onDrop = { promptId ->
                viewModel.dropQueuedPrompt(promptId, restoreToDraft = false)
            },
        )
        if (state.running && hasActiveTodo && !allTodoDone) {
            TodoFloatingBar(
                items = todoItems,
                sessionKey = state.sessionId.orEmpty(),
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(
                        horizontal = LocalAragentSpacingTokens.current.sm,
                        vertical = LocalAragentSpacingTokens.current.xs,
                    ),
            )
        }
        if (error != null && errorBannerVisible) {
            ErrorBannerCard(
                errorText = error,
                onDismiss = viewModel::dismissError,
                modifier = Modifier.padding(
                    horizontal = LocalAragentSpacingTokens.current.sm,
                    vertical = LocalAragentSpacingTokens.current.xs,
                ),
            )
        }
        if (interruptedBannerVisible) {
            InterruptedBanner(
                state = state,
                onDismiss = { statusInterruptedDismissed = true },
            )
        }
        if (corruptBannerVisible) {
            CorruptBanner(state)
        }
        if (hookBannerVisible) {
            HookWarningsBanner(
                warnings = state.hookWarnings,
                pendingNextSession = state.hookPendingNextSession,
                onDismiss = viewModel::dismissHookWarnings,
                onDisableHooks = { viewModel.setHooksEnabled(false) },
                onTrustHooks = if (state.hookWarnings.any { it.code == HOOKS_UNTRUSTED_CODE }) {
                    viewModel::confirmHookTrust
                } else {
                    null
                },
            )
        }
        val contextPercent = state.contextPercent
        val compactionWarnKey = contextPercent?.let { "warn:$it" }
        val compactionBannerShouldShow =
            contextPercent != null && shouldShowCompactionBanner(contextPercent)
        val compactionBannerNotDismissed = dismissedCompactionWarnKey != compactionWarnKey
        val showCompactionWarnBanner =
            compactionBannerShouldShow && compactionBannerNotDismissed && contextWarnBannerVisible
        if (showCompactionWarnBanner) {
            Surface(
                color = MaterialTheme.colorScheme.surfaceContainerHigh,
                contentColor = MaterialTheme.colorScheme.onSurface,
                shape = stripeAwareShape(active = true),
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(
                        horizontal = LocalAragentSpacingTokens.current.sm,
                        vertical = LocalAragentSpacingTokens.current.xs,
                    ),
            ) {
                Box(modifier = Modifier.fillMaxWidth().height(IntrinsicSize.Max)) {
                    LeftStripe(
                        color = LocalStatusColors.current.warning,
                        modifier = Modifier.align(Alignment.CenterStart),
                    )
                Row(
                    modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.dense),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.Warning,
                        contentDescription = null,
                        tint = LocalStatusColors.current.warning,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                    )
                    Text(
                        text = stringResource(R.string.context_warn_title, contextPercent),
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.weight(1f),
                    )
                    val compactDescription = stringResource(R.string.context_compact_action)
                    IconButton(
                        // Same confirmation popover as the TopBar action:
                        // one confirm path for both entry points.
                        onClick = { compactConfirmVisible = true },
                        enabled = canRequestManualCompaction(state),
                        modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        if (state.compactionInFlight) {
                            CircularProgressIndicator(
                                modifier = Modifier
                                    .size(LocalAragentDimensTokens.current.iconMd)
                                    .semantics { contentDescription = compactDescription },
                                strokeWidth = 2.dp,
                            )
                        } else {
                            Icon(
                                imageVector = AragentIcons.Outlined.ServerStack,
                                contentDescription = compactDescription,
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                            )
                        }
                    }
                    IconButton(
                        onClick = onOpenSessionInfo,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Icon(
                            imageVector = AragentIcons.Outlined.Info,
                            contentDescription = stringResource(R.string.context_warn_info_description),
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                        )
                    }
                    IconButton(
                        onClick = { dismissedCompactionWarnKey = compactionWarnKey },
                        modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = stringResource(R.string.compaction_feedback_dismiss),
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                        )
                    }
                }
                }
            }
        }
        val compactionFeedback = state.compactionFeedback
        val compactionFeedbackKey = compactionFeedback?.let { "${it.tokensBefore}:${it.tokensAfter}" }
        if (compactionFeedback != null &&
            dismissedCompactionFeedbackKey != compactionFeedbackKey &&
            compactionFeedbackBannerVisible
        ) {
            Surface(
                color = MaterialTheme.colorScheme.surfaceContainerHigh,
                contentColor = MaterialTheme.colorScheme.onSurface,
                shape = stripeAwareShape(active = true),
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(
                        horizontal = LocalAragentSpacingTokens.current.sm,
                        vertical = LocalAragentSpacingTokens.current.xs,
                    ),
            ) {
                Box(modifier = Modifier.fillMaxWidth().height(IntrinsicSize.Max)) {
                    LeftStripe(
                        color = LocalStatusColors.current.success,
                        modifier = Modifier.align(Alignment.CenterStart),
                    )
                    Row(
                        modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.dense),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
                    ) {
                        Text(
                            text = stringResource(
                                R.string.compaction_feedback,
                                formatCompactionDelta(compactionFeedback),
                            ),
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.weight(1f),
                        )
                        IconButton(
                            onClick = {
                                dismissedCompactionFeedbackKey = compactionFeedbackKey
                                viewModel.dismissCompactionFeedback()
                            },
                            modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Close,
                                contentDescription = stringResource(R.string.compaction_feedback_dismiss),
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                            )
                        }
                    }
                }
            }
        }
        val rateLimitDeadline = state.rateLimitDeadlineMs
        if (rateLimitDeadline != null) {
            // Deadline dismissal runs regardless of which banner owns the
            // slot: a rate limit that expires under a higher-priority
            // banner must not flash "0s" once that banner clears.
            LaunchedEffect(rateLimitDeadline) {
                val remainingMs = rateLimitDeadline - System.currentTimeMillis()
                if (remainingMs > 0L) {
                    delay(remainingMs)
                }
                viewModel.dismissRateLimit()
            }
        }
        if (rateLimitDeadline != null && rateLimitBannerVisible) {
            var secondsLeft by remember(rateLimitDeadline) {
                mutableStateOf(
                    ((rateLimitDeadline - System.currentTimeMillis()) / 1000L).coerceAtLeast(0L),
                )
            }
            LaunchedEffect(rateLimitDeadline) {
                while (true) {
                    val remainingMs = rateLimitDeadline - System.currentTimeMillis()
                    if (remainingMs <= 0L) {
                        break
                    }
                    secondsLeft = (remainingMs / 1000L).coerceAtLeast(0L)
                    delay(1_000L)
                }
            }
            Surface(
                color = MaterialTheme.colorScheme.surfaceContainerHigh,
                contentColor = MaterialTheme.colorScheme.onSurface,
                shape = stripeAwareShape(active = true),
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(
                        horizontal = LocalAragentSpacingTokens.current.sm,
                        vertical = LocalAragentSpacingTokens.current.xs,
                    ),
            ) {
                Box(modifier = Modifier.fillMaxWidth().height(IntrinsicSize.Max)) {
                    LeftStripe(
                        color = MaterialTheme.colorScheme.error,
                        modifier = Modifier.align(Alignment.CenterStart),
                    )
                Row(
                    modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.dense),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
                ) {
                    Text(
                        text = stringResource(R.string.rate_limit_title, secondsLeft),
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.weight(1f),
                    )
                    IconButton(
                        onClick = onOpenModelPicker,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Icon(
                            imageVector = AragentIcons.Outlined.SwapHorizontal,
                            contentDescription = stringResource(R.string.rate_limit_switch_model_description),
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                        )
                    }
                    IconButton(
                        onClick = viewModel::dismissRateLimit,
                        modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = stringResource(R.string.rate_limit_dismiss_description),
                            modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                        )
                    }
                }
                }
            }
        }
            }
        }
        val approval = state.approval
        val approvalReceipt = state.approvalReceipt
        val ask = state.ask
        // Approval/Ask exclusivity: never two full faces. Approval wins by
        // default; tapping the folded row swaps focus to the other face.
        // While a sent receipt shows (~1.2s) it takes the head's place
        // alone — the next head/ask waits underneath, no folded rows.
        var approvalFocused by rememberSaveable(approval?.requestId, ask?.requestId) { mutableStateOf(true) }
        // Sheet dismissed (swipe/scrim/back) collapses the ask to its
        // folded row instead of cancelling; keyed by requestId so a new
        // ask always presents expanded. Drafts survive in AskCard's
        // rememberSaveable state.
        var askSheetCollapsed by rememberSaveable(ask?.requestId) { mutableStateOf(false) }
        // AskCard keeps its draft answers in rememberSaveable; retaining
        // its saveable subtree here lets drafts/selection survive sheet
        // collapse, approval focus swaps, and other-sheet suppression.
        val askSaveableStateHolder = rememberSaveableStateHolder()
        val pendingApprovals = state.pendingApprovals.ifEmpty { listOfNotNull(approval) }
        if (approvalReceipt != null) {
            ApprovalCard(
                approval = approvalReceipt,
                error = null,
                submitting = false,
                onRespond = { _, _ -> },
                queuePosition = 1,
                queueTotal = pendingApprovals.size + 1,
                receiptMode = true,
            )
        } else if (approval != null) {
            if (ask == null || approvalFocused) {
                ApprovalCard(
                    approval = approval,
                    error = state.error,
                    submitting = state.approvalSubmitting,
                    onRespond = viewModel::respondApproval,
                    queuePosition = 1,
                    queueTotal = pendingApprovals.size,
                    onStopAll = viewModel::stopApprovals,
                )
            } else {
                FoldedApprovalRow(
                    approval = approval,
                    queuePosition = 1,
                    queueTotal = pendingApprovals.size,
                    onClick = {
                        approvalFocused = true
                        scrollToApprovalCall(approval.callId)
                    },
                )
            }
            pendingApprovals.drop(1).forEachIndexed { index, queued ->
                FoldedApprovalRow(
                    approval = queued,
                    queuePosition = index + 2,
                    queueTotal = pendingApprovals.size,
                    onClick = { scrollToApprovalCall(queued.callId) },
                )
            }
        }
        if (ask != null && approvalReceipt == null) {
            // Active ask presents as a modal sheet; the folded row is its
            // only inline face (approval-focused, sheet-dismissed, or while
            // the sessions sheet is up — never two modal sheets, never both
            // faces at once).
            val askSheetVisible = (approval == null || !approvalFocused) &&
                !askSheetCollapsed &&
                !otherSheetOpen &&
                state.destination != AppDestination.Sessions &&
                state.destination != AppDestination.Diagnostics &&
                state.destination != AppDestination.Files
            if (askSheetVisible) {
                askSaveableStateHolder.SaveableStateProvider(ask.requestId) {
                    AskSheet(
                        ask = ask,
                        error = state.error,
                        submitting = state.askSubmitting,
                        onRespond = viewModel::respondAsk,
                        onDismiss = { askSheetCollapsed = true },
                    )
                }
            } else {
                FoldedAskRow(
                    ask = ask,
                    onClick = {
                        approvalFocused = false
                        askSheetCollapsed = false
                    },
                )
            }
        }
        val currentModelOption = state.modelOptions.firstOrNull {
            it.modelId == state.model || it.label == state.model || "${it.provider}/${it.modelId}" == state.model
        }
        val modelSupportsImages = currentModelOption.supportsImagesOrNullModelPermit()
        ComposerPanel(
            applyImePadding = false,
            statusRow = statusBar,
            queuedRow = statusDockContent,
            queuedVisible = statusDockVisible,
        ) {
            ChatComposerCore(
                draft = state.input,
                sessionId = state.sessionId,
                streaming = state.running,
                enabled = state.connected && state.sessionId != null,
                sendEnabled = state.model.isNotBlank() && !state.sessionInfo.corrupt && !state.sessionBusy,
                placeholder = placeholder,
                onDraftChange = viewModel::updateInput,
                onSend = { text ->
                    // Own-message send pins explicitly, but only once the
                    // send is accepted: a rejected send (disconnected,
                    // busy, corrupt, empty) must not yank the viewport
                    // away from the user's reading position. state.input
                    // already holds the draft that sendMessage() reads.
                    val sendable = state.connected && state.sessionId != null && state.model.isNotBlank()
                    val notBlocked = !state.sessionInfo.corrupt && !state.sessionBusy
                    val hasContent = text.isNotBlank() || state.pendingAttachments.isNotEmpty()
                    val accepted = sendable && notBlocked && hasContent
                    if (accepted) {
                        val pinned = resolveFollowState(followState, explicitPin = true)
                        if (pinned != followState) logFollowTransition(followState, pinned, "send")
                        followState = pinned
                        followDetachedFromBottom = false
                        viewModel.sendMessage()
                    }
                    accepted
                },
                // Stop haptic lives in ChatComposerCore at the button site.
                onAbort = viewModel::cancelTurn,
                aborting = state.cancelling,
                onAttachClick = if (state.connected && state.sessionId != null && modelSupportsImages) {
                    { pickImage.launch("image/*") }
                } else {
                    null
                },
                onAttachFileClick = if (state.connected && state.sessionId != null) {
                    {
                        // */* is the SAF contract for maximal provider coverage:
                        // code/text files often arrive as octet-stream from
                        // third-party managers; the reader sniffs content.
                        pickFile.launch(arrayOf("*/*"))
                    }
                } else {
                    null
                },
                hasAttachments = state.pendingAttachments.isNotEmpty(),
                slashCommands = listOf(
                    ChatSlashCommand("new", stringResource(R.string.slash_new_description)),
                    ChatSlashCommand("model", stringResource(R.string.slash_model_description)),
                    ChatSlashCommand(
                        "thinking",
                        stringResource(R.string.slash_thinking_description),
                    ),
                ),
                onSlashCommand = { command ->
                    when (command.name) {
                        "new" -> viewModel.newSession()
                        "model" -> onOpenModelPicker()
                        "thinking" -> {
                            val levels = currentModelOption?.effectiveThinkingLevels().orEmpty()
                            if (levels.isNotEmpty()) {
                                val next = levels[
                                    (levels.indexOf(state.thinkingLevel) + 1).mod(levels.size)
                                ]
                                viewModel.selectThinkingLevel(next)
                            }
                        }
                    }
                },
                fileSuggestions = state.fileSuggestions,
                attachmentStrip = {
                    PendingAttachmentStrip(
                        attachments = state.pendingAttachments,
                        onRemove = viewModel::removePendingAttachment,
                    )
                },
            )
        }
    }
}

/** Resolver metadata for a picked attachment (name + reported mime);
 *  content is sniffed and streamed by the ViewModel, never buffered
 *  whole here. */
private fun readPickedMeta(
    context: android.content.Context,
    uri: android.net.Uri,
): PickedMeta? = runCatching {
    val resolver = context.contentResolver
    var name = ""
    resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
        if (cursor.moveToFirst()) {
            val column = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            if (column >= 0) name = cursor.getString(column).orEmpty()
        }
    }
    PickedMeta(name, resolver.getType(uri).orEmpty())
}.getOrNull()

/** Thumbnail strip of staged attachments above the composer, each with
 *  a remove affordance (OMP TS composer chips, adapted). */
@Composable
private fun PendingAttachmentStrip(
    attachments: List<UiAttachment>,
    onRemove: (Int) -> Unit,
) {
    if (attachments.isEmpty()) return
    val context = LocalContext.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.dense),
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
    ) {
        attachments.forEachIndexed { index, attachment ->
            Box {
                val bitmap by produceState<androidx.compose.ui.graphics.ImageBitmap?>(
                    null,
                    index,
                    attachment.dataBase64.length,
                    attachment.dataBase64.hashCode(),
                    attachment.stagedPath,
                ) {
                    value = withContext(Dispatchers.Default) {
                        if (attachment.dataBase64.isNotBlank()) {
                            decodeChatAttachmentBitmap(attachment.dataBase64, maxPx = 256)
                        } else {
                            decodeStagedThumbnail(context, attachment.stagedPath)
                        }
                    }
                }
                val bmp = bitmap
                if (bmp != null) {
                    Image(
                        bitmap = bmp,
                        contentDescription = attachment.name.ifBlank { "Attached image" },
                        contentScale = ContentScale.Crop,
                        modifier = Modifier
                            .size(56.dp)
                            .clip(MaterialTheme.shapes.small),
                    )
                } else {
                    Surface(
                        shape = MaterialTheme.shapes.small,
                        color = MaterialTheme.colorScheme.surfaceContainerHigh,
                        modifier = Modifier.size(56.dp),
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            Text(
                                text = attachment.name.take(8).ifBlank { "?" },
                                style = MaterialTheme.typography.labelSmall,
                                maxLines = 1,
                            )
                        }
                    }
                }
                IconButton(
                    onClick = { onRemove(index) },
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .size(48.dp),
                ) {
                    Box(
                        modifier = Modifier.fillMaxSize(),
                        contentAlignment = Alignment.TopEnd,
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = stringResource(R.string.attachment_remove_description),
                            modifier = Modifier
                                .padding(top = 3.dp, end = 3.dp)
                                .size(LocalAragentDimensTokens.current.iconSm),
                        )
                    }
                }
            }
        }
    }
}

private val NOTICE_ROLES = setOf("status", "cancel", "compaction")

/** Transient pending-config badges (`AtCompaction` / `NextSession`)
 *  rendered in chat order directly under the last turn footer: a
 *  fixed, non-interactive italic block (never floating or overlaid),
 *  with vertical spacing; disappears when its boundary clears it. */
@Suppress("FunctionNaming")
@Composable
private fun ConfigPendingBadgesBlock(badges: ConfigPendingBadges) {
    if (badges.isEmpty) return
    val spacing = LocalAragentSpacingTokens.current
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
        shape = stripeAwareShape(active = false),
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = spacing.sm),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = spacing.dense, vertical = spacing.xs),
            verticalArrangement = Arrangement.spacedBy(spacing.xxs),
        ) {
            if (badges.atCompaction.isNotEmpty()) {
                PendingConfigBadgeText(R.string.config_pending_compaction)
            }
            if (badges.nextSession.isNotEmpty()) {
                PendingConfigBadgeText(R.string.config_pending_next_session)
            }
            if (badges.restart.isNotEmpty()) {
                PendingConfigBadgeText(R.string.config_pending_restart)
            }
        }
    }
}

@Suppress("FunctionNaming")
@Composable
private fun PendingConfigBadgeText(labelRes: Int) {
    Text(
        text = stringResource(labelRes),
        style = MaterialTheme.typography.bodySmall,
        fontStyle = FontStyle.Italic,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

@Suppress("FunctionNaming", "LongParameterList")
@Composable
private fun TimelineMessage(
    message: ChatMessage,
    menuActions: MessageMenuActions,
    thinkingParts: List<String> = emptyList(),
) {
    val context = LocalContext.current
    when (message.role) {
        "user" -> UserMessageBubble(
            message = message,
            menuActions = menuActions,
            stagedThumbnailDecoder = { stagedPath ->
                decodeStagedThumbnail(context, stagedPath)
            },
        )
        "assistant" -> AssistantMessageCard(
            message = message,
            menuActions = menuActions,
            thinkingParts = thinkingParts.ifEmpty { null },
        )
        "status", "cancel", "compaction" -> TimelineNotice(message)
        else -> AssistantMessageCard(
            message = message,
            menuActions = menuActions,
            thinkingParts = thinkingParts.ifEmpty { null },
        )
    }
}

@Composable
private fun TimelineNotice(message: ChatMessage) {
    val cancelled = message.role == "cancel"
    val compaction = message.role == "compaction"
    // Cancelled outcome is shown only by the turn footer; no notice chip.
    if (cancelled) return
    val neutral = compaction
    val label = stringResource(
        when {
            compaction -> R.string.timeline_compaction
            else -> R.string.timeline_status
        },
    )
    val noticeDescription = stringResource(
        R.string.timeline_notice_description,
        label,
        message.text,
    )
    if (compaction) {
        val summary = if (message.text.isNotBlank()) "$label ${message.text}" else label
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .semantics { contentDescription = noticeDescription },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
        ) {
            HorizontalDivider(
                modifier = Modifier.weight(1f),
                color = MaterialTheme.colorScheme.outlineVariant,
            )
            Text(
                text = summary,
                style = MaterialTheme.typography.labelSmall.copy(
                    fontFeatureSettings = "tnum",
                ),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                softWrap = false,
            )
            HorizontalDivider(
                modifier = Modifier.weight(1f),
                color = MaterialTheme.colorScheme.outlineVariant,
            )
        }
        return
    }
    val containerColor = MaterialTheme.colorScheme.surfaceContainerHigh
    val contentColor = if (neutral) {
        MaterialTheme.colorScheme.onSurfaceVariant
    } else {
        MaterialTheme.colorScheme.onSurface
    }
    Surface(
        color = containerColor,
        contentColor = contentColor,
        shape = stripeAwareShape(active = !neutral),
        modifier = Modifier
            .fillMaxWidth()
            .semantics { contentDescription = noticeDescription },
    ) {
        Box(modifier = Modifier.fillMaxWidth().height(IntrinsicSize.Max)) {
            LeftStripe(
                color = if (neutral) Color.Transparent else MaterialTheme.colorScheme.error,
                modifier = Modifier.align(Alignment.CenterStart),
            )
        Row(
            modifier = Modifier.padding(
                horizontal = 10.dp,
                vertical = 3.dp,
            ),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
        ) {
            Icon(
                imageVector = when {
                    cancelled -> AragentIcons.Outlined.Stop
                    compaction -> AragentIcons.Outlined.History
                    else -> AragentIcons.Outlined.ErrorOutline
                },
                contentDescription = null,
                tint = if (neutral) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.error,
                modifier = Modifier.size(LocalAragentDimensTokens.current.iconSmMd),
            )
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium,
                fontWeight = normalizedFontWeight(FontWeight.SemiBold, systemFontWeightAdjustment()),
            )
            Text(
                text = message.text,
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.weight(1f),
            )
        }
        }
    }
}






@Composable
@Suppress("FunctionNaming")
private fun InterruptedBanner(
    state: AgentChatUiState,
    onDismiss: () -> Unit,
) {
    val calls = state.sessionInfo.interruptedCalls
    val turns = state.sessionInfo.interruptedTurns
    if (calls > 0 || turns > 0) {
        Surface(
            color = MaterialTheme.colorScheme.surfaceContainerHigh,
            shape = MaterialTheme.shapes.small,
            modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.xs).fillMaxWidth(),
        ) {
            Row(
                modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.xs),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.chat_interrupted_banner, calls, turns),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f),
                )
                IconButton(onClick = onDismiss) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = stringResource(R.string.chat_interrupted_dismiss),
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                    )
                }
            }
        }
    }
}

@Composable
private fun CorruptBanner(state: AgentChatUiState) {
    if (state.sessionInfo.corrupt) {
        Surface(
            color = MaterialTheme.colorScheme.surfaceContainerHigh,
            shape = stripeAwareShape(active = true),
            modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.xs).fillMaxWidth(),
        ) {
        Box(modifier = Modifier.fillMaxWidth().height(IntrinsicSize.Max)) {
            LeftStripe(
                color = MaterialTheme.colorScheme.error,
                modifier = Modifier.align(Alignment.CenterStart),
            )
            Text(
                text = stringResource(R.string.chat_corrupt_readonly),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurface,
                modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.md, vertical = LocalAragentSpacingTokens.current.sm),
            )
        }
        }
    }
}

/** `session.status` `hook_warnings` code for an untrusted project
 *  hooks snapshot — the only warning that offers a Trust button. */
private const val HOOKS_UNTRUSTED_CODE = "hooks_untrusted"

/** Compact hook-warnings dock banner (ATT-44 4.5): warning messages,
 *  the next-session note while the change is pending, and Dismiss /
 *  Trust / Disable hooks actions wired to the ViewModel contract. */
@Composable
@Suppress("FunctionNaming")
private fun HookWarningsBanner(
    warnings: List<HookWarningUi>,
    pendingNextSession: Boolean,
    onDismiss: () -> Unit,
    onDisableHooks: () -> Unit,
    onTrustHooks: (() -> Unit)?,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = MaterialTheme.colorScheme.onSurface,
        shape = stripeAwareShape(active = true),
        modifier = Modifier
            .fillMaxWidth()
            .padding(
                horizontal = LocalAragentSpacingTokens.current.sm,
                vertical = LocalAragentSpacingTokens.current.xs,
            ),
    ) {
        Box(modifier = Modifier.fillMaxWidth().height(IntrinsicSize.Max)) {
            LeftStripe(
                color = LocalStatusColors.current.warning,
                modifier = Modifier.align(Alignment.CenterStart),
            )
            Column(
                modifier = Modifier.padding(
                    horizontal = LocalAragentSpacingTokens.current.md,
                    vertical = LocalAragentSpacingTokens.current.sm,
                ),
                verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
            ) {
                warnings.forEach { warning ->
                    Text(
                        text = warning.message.ifBlank { warning.code },
                        style = MaterialTheme.typography.bodySmall,
                        maxLines = 3,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (pendingNextSession) {
                    Text(
                        text = stringResource(R.string.hooks_pending_next_session),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                HookWarningActionsRow(
                    onDismiss = onDismiss,
                    onDisableHooks = onDisableHooks,
                    onTrustHooks = onTrustHooks,
                )
            }
        }
    }
}

/** Action row of the hook-warnings dock banner (extracted so
 *  `HookWarningsBanner` stays within the LongMethod budget). */
@Composable
@Suppress("FunctionNaming")
private fun HookWarningActionsRow(
    onDismiss: () -> Unit,
    onDisableHooks: () -> Unit,
    onTrustHooks: (() -> Unit)?,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.End,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        TextButton(onClick = onDismiss) {
            Text(text = stringResource(R.string.chat_interrupted_dismiss))
        }
        if (onTrustHooks != null) {
            TextButton(onClick = onTrustHooks) {
                Text(text = stringResource(R.string.chat_hooks_trust))
            }
        }
        TextButton(onClick = onDisableHooks) {
            Text(text = stringResource(R.string.chat_hooks_disable))
        }
    }
}

@Composable
private fun TodoFloatingBar(items: List<TodoUiItem>, sessionKey: String = "", modifier: Modifier = Modifier) {
        // Shell+Tokens (owner): flat 48dp summary row and a 1dp divider
        // above the expanded list; no chevron button, the whole row
        // toggles expansion. A thin progress bar under the summary row
        // tracks completed/total in both states. On an items change
        // the bar auto-reveals into its expanded list for a preview
        // window, then collapses back — unless the user expanded it
        // manually, which always wins.
    var listExpanded by rememberSaveable(sessionKey) { mutableStateOf(false) }
    var previewExpanded by remember(sessionKey) { mutableStateOf(false) }
    val canExpand = items.size > 1
    val effectiveExpanded = (listExpanded || previewExpanded) && canExpand
    val current = items.firstOrNull { it.status == "in_progress" }
        ?: items.firstOrNull { it.status == "blocked" }
        ?: items.firstOrNull { it.status == "pending" }
    val doneCount = todoDoneCount(items)
    val reduceMotion = rememberReduceMotion()
    val animMs = if (reduceMotion) 0 else TODO_EXPAND_ANIM_MS
    val itemsKey = todoItemsChangeKey(items)
    var previousItemsKey by remember(sessionKey) { mutableStateOf<String?>(null) }
    LaunchedEffect(itemsKey) {
        val shouldPreview = shouldPreviewTodoChange(
            previousKey = previousItemsKey,
            newKey = itemsKey,
            manuallyExpanded = listExpanded,
        )
        previousItemsKey = itemsKey
        if (shouldPreview && canExpand && !reduceMotion) {
            previewExpanded = true
            delay(TODO_PREVIEW_MS)
            previewExpanded = false
        }
    }
    val animatedFraction by animateFloatAsState(
        targetValue = todoProgressFraction(doneCount, items.size),
        animationSpec = tween(durationMillis = animMs),
        label = "todoProgress",
    )
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = RectangleShape,
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(LocalAragentDimensTokens.current.touchTarget)
                    .clickable {
                        if (canExpand) {
                            // A tap flips the *visible* state and ends
                            // any auto-preview, so manual toggling
                            // never appears to do nothing mid-preview.
                            val wasExpanded = effectiveExpanded
                            previewExpanded = false
                            listExpanded = !wasExpanded
                        }
                    }
                    .padding(horizontal = LocalAragentSpacingTokens.current.md),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
            ) {
                Text(
                    text = current?.content ?: stringResource(R.string.chat_todo_done),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = "$doneCount/${items.size}",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                )
            }
            // Thin completed/total progress bar: visible in the
            // compact one-line state and while expanded alike.
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(3.dp)
                    .background(MaterialTheme.colorScheme.outlineVariant.copy(alpha = AragentAlpha.alpha55)),
            ) {
                if (animatedFraction > 0f) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth(animatedFraction)
                            .height(3.dp)
                            .background(MaterialTheme.colorScheme.primary),
                    )
                }
            }
            AnimatedVisibility(
                visible = effectiveExpanded,
                enter = fadeIn(tween(animMs)) +
                    expandVertically(tween(animMs), expandFrom = Alignment.Top),
                exit = fadeOut(tween(animMs)) +
                    shrinkVertically(tween(animMs), shrinkTowards = Alignment.Top),
            ) {
                TodoExpandedList(items = items)
            }
        }
    }
}

/** Expanded todo list under the divider: dock-capped scrollable rows
 *  (ATT-44 4.2), each keyed by its stable snapshot identity. */
@Composable
@Suppress("FunctionNaming")
private fun TodoExpandedList(items: List<TodoUiItem>) {
    Column(modifier = Modifier.fillMaxWidth()) {
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        Column(
            modifier = Modifier
                .fillMaxWidth()
                // Dock-capped (ATT-44 4.2): the expanded list
                // stays inside the bottom-dock height budget.
                .heightIn(max = 120.dp)
                .verticalScroll(rememberScrollState())
                .padding(bottom = LocalAragentSpacingTokens.current.sm),
        ) {
            items.forEachIndexed { index, item ->
                key(todoItemsChangeKey(listOf(item)) + "@$index") {
                    // Summary-surface states: done dimmed, pending
                    // dimmer, in_progress bright, blocked bright
                    // with an error glyph (no strikethrough here —
                    // the timeline todo card owns that treatment).
                    val itemColor = when (item.status) {
                        "in_progress", "blocked" -> MaterialTheme.colorScheme.onSurface
                        "completed", "abandoned", "skipped" -> MaterialTheme.colorScheme.onSurfaceVariant
                        else -> MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60)
                    }
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(
                                horizontal = LocalAragentSpacingTokens.current.md,
                                vertical = LocalAragentSpacingTokens.current.xs,
                            ),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                    ) {
                        TodoStatusIcon(status = item.status)
                        Text(
                            text = if (item.blocker.isNotBlank()) {
                                "${item.content} — ${item.blocker}"
                            } else {
                                item.content
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = itemColor,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }
        }
    }
}

/** True when a working->idle transition after a long turn (>=30s) should
 *  play the completion haptic. */
internal fun shouldPlayCompletionHaptic(workingStartedAtMs: Long?, nowMs: Long): Boolean {
    val startedAtMs = workingStartedAtMs ?: return false
    return nowMs - startedAtMs >= 30_000L
}

/** Layout emission for the pinned follow effect (forward layout). */
private data class PinLayoutSnapshot(
    val contentEndPx: Float,
    val lastVisibleBottomPx: Int,
    val unseenBelowHeightPx: Float,
    val viewportEndOffset: Int,
    val isScrollInProgress: Boolean,
    val isProgrammaticScroll: Boolean,
    val totalItemsCount: Int,
)

/** Divider shown in the feed when consecutive assistant messages came
 *  from different models. */
@Suppress("FunctionNaming")
@Composable
private fun ModelChangeDivider(model: String) {
    val spacing = LocalAragentSpacingTokens.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = spacing.xs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        HorizontalDivider(
            modifier = Modifier.weight(1f),
            thickness = 1.dp,
            color = MaterialTheme.colorScheme.outlineVariant,
        )
        Text(
            text = stringResource(
                R.string.chat_model_changed,
                modelDisplayName(model),
            ),
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        HorizontalDivider(
            modifier = Modifier.weight(1f),
            thickness = 1.dp,
            color = MaterialTheme.colorScheme.outlineVariant,
        )
    }
}

/** True when this row is an expanded digest neighbor: a digest tool
 *  card opened individually or a digest header whose run is expanded. */
private fun TimelineRow.isExpandedDigestRow(
    openToolIds: Set<String>,
    expandedDigestKeys: Set<String>,
): Boolean = when (this) {
    is TimelineRow.DigestTool -> tool.id in openToolIds
    is TimelineRow.TurnDigestHeader -> turnKey in expandedDigestKeys
    else -> false
}

private fun TimelineRow.digestGroupKey(): String? = when (this) {
    is TimelineRow.TurnDigestHeader -> turnKey
    is TimelineRow.DigestTool -> turnKey
    else -> null
}

internal fun shortSessionId(id: String): String =
    if (id.length <= 8) id else id.take(8)

internal fun workspaceDisplayName(path: String): String {
    val trimmed = path.trim()
    val withoutTrailing = trimmed.trimEnd('/', '\\')
    if (withoutTrailing.isEmpty()) return trimmed
    return withoutTrailing
        .substringAfterLast('/')
        .substringAfterLast('\\')
        .ifBlank { trimmed }
}
