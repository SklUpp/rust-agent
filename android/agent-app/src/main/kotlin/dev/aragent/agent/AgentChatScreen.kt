package dev.aragent.agent

import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalContext
import dev.aragent.core.chatui.decodeChatAttachmentBitmap
import android.provider.OpenableColumns
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import androidx.compose.foundation.clickable
import androidx.compose.foundation.background
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.Menu
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SmallFloatingActionButton
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.IconButton
import androidx.compose.material3.rememberDrawerState
import androidx.compose.material3.HorizontalDivider
import dev.aragent.core.chatui.TurnDigestRow
import kotlinx.coroutines.delay
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Brush
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import kotlin.math.roundToInt
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.JsonPrimitive
import java.util.Date
import java.util.Locale
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.aragent.core.chatui.AssistantMessageCard
import dev.aragent.core.chatui.ChevronGlyph
import dev.aragent.core.chatui.ChatComposerCore
import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatModelOption
import dev.aragent.core.chatui.ChatStatusBar
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ToolRun
import dev.aragent.core.chatui.ChatTurnFooter
import dev.aragent.core.chatui.LocalWorkspaceRoot
import dev.aragent.core.chatui.LocalTickerMs
import dev.aragent.core.chatui.FoldScrollCompensation
import dev.aragent.core.chatui.LocalFoldScrollCompensation
import dev.aragent.core.chatui.ChatTurnOutcome
import dev.aragent.core.chatui.ChatTurnSummary
import dev.aragent.core.chatui.MessageMenuActions
import dev.aragent.core.chatui.ModelPickerSheet
import dev.aragent.core.chatui.ToolExecutionCard
import dev.aragent.core.chatui.UserMessageBubble
import dev.aragent.core.chatui.R as SharedR
import dev.aragent.core.ui.LeftStripe
import dev.aragent.core.chatui.stripeAwareShape
import dev.aragent.core.chatui.TodoStatusIcon
import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.interaction.collectIsDraggedAsState
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.AragentAlertDialog
import dev.aragent.core.routerui.RouterScreen
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.ErrorStateCard
import dev.aragent.core.ui.rememberClipboardCopy
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull

@Composable
fun AgentChatScreen(viewModel: AgentChatViewModel) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    var modelPickerOpen by rememberSaveable { mutableStateOf(false) }
    var sessionInfoOpen by rememberSaveable { mutableStateOf(false) }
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
    // Pending rewind confirmation target (destructive + irreversible).
    var rewindTarget by remember { mutableStateOf<ChatMessage?>(null) }
    val menuActions = remember(
        scope,
        copyText,
        copiedMessage,
        quotedMessage,
        forkFailed,
        rewindFailed,
    ) {
        MessageMenuActions(
            onCopy = { message ->
                copyText(message.text) { snackbarHostState.showSnackbar(copiedMessage) }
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
                rewindTarget = message
            },
        )
    }
    rewindTarget?.let { target ->
        AragentAlertDialog(
            title = stringResource(R.string.message_rewind_title),
            onDismissRequest = { rewindTarget = null },
            text = stringResource(R.string.message_rewind_message),
            confirmLabel = stringResource(R.string.message_rewind_confirm),
            confirmColor = MaterialTheme.colorScheme.error,
            onConfirm = {
                rewindTarget = null
                viewModel.rewindFromMessage(target, onFailure = {
                    scope.launch {
                        snackbarHostState.showSnackbar(rewindFailed)
                    }
                })
            },
            dismissLabel = stringResource(R.string.cancel),
            onDismiss = { rewindTarget = null },
        )
    }
    val modelPillText = if (state.model.isBlank()) {
        stringResource(R.string.model_select_placeholder)
    } else {
        state.model
    }
    val workspaceLabel = remember(state.sessionInfo.workspace) {
        val workspace = state.sessionInfo.workspace.trim()
        if (workspace.isNotEmpty()) workspaceDisplayName(workspace) else ""
    }
    val sessionShort = state.sessionId?.takeIf { it.isNotBlank() }?.let(::shortSessionId).orEmpty()
    val sessionFallback = sessionContextLabel(state)
    val statusLabel = agentStatusLabel(state)
    val statusKind = chatStatusKindFor(state)
    val drawerState = rememberDrawerState(initialValue = DrawerValue.Closed)
    ModalNavigationDrawer(
        drawerState = drawerState,
        gesturesEnabled = !state.providerOpen && !state.connecting,
        drawerContent = {
            AgentSidebar(
                state = state,
                canMutateSession = canMutateSession,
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
                onCancelTurn = {
                    scope.launch {
                        drawerState.close()
                        viewModel.cancelTurn()
                    }
                },
            )
        },
    ) {
        Scaffold(
            snackbarHost = { SnackbarHost(hostState = snackbarHostState) },
        ) { padding ->
        BackHandler(enabled = state.providerOpen) {
            viewModel.closeProviders()
        }
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .consumeWindowInsets(padding)
                .imePadding(),
        ) {
            if (state.providerOpen) {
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
                    LaunchedEffect(state.providerOpen, state.router.status, state.connected, state.connecting) {
                        // Keystore/prefs read must not run in composition on
                        // the main thread. Keep the last loaded key until the
                        // refresh lands: RouterScreen only sends it with the
                        // initial/reload WebView loads, so an empty-key first
                        // frame would bake in unauthenticated headers.
                        managementKey = withContext(Dispatchers.IO) {
                            viewModel.providerManagementSecret()
                        }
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
                    else -> ChatContent(
                        state = state,
                        viewModel = viewModel,
                        menuActions = menuActions,
                        onOpenSidebar = {
                            scope.launch { drawerState.open() }
                        },
                        onOpenModelPicker = { modelPickerOpen = true },
                        onOpenSessionInfo = { sessionInfoOpen = true },
                        statusBar = {
                            val contextPercent = state.contextPercent
                            ChatStatusBar(
                                status = statusLabel,
                                active = state.running,
                                model = modelPillText,
                                session = if (workspaceLabel.isNotBlank()) {
                                    sessionShort
                                } else {
                                    sessionFallback
                                },
                                statusKind = statusKind,
                                workspace = workspaceLabel,
                                contextPercent = contextPercent,
                                onModelClick = if (state.connected && !state.connecting) {
                                    { modelPickerOpen = true }
                                } else {
                                    null
                                },
                                onSessionInfoClick = { sessionInfoOpen = true },
                                modifier = Modifier.fillMaxWidth(),
                            )
                        },
                    )
                }
            }
        }
        if (state.sessionsOpen) {
            SessionsSheet(
                state = state,
                viewModel = viewModel,
                onOpenSessionInfo = {
                    viewModel.closeSessions()
                    sessionInfoOpen = true
                },
            )
        }
        if (sessionInfoOpen) {
            SessionInfoSheet(
                state = state,
                onDismiss = { sessionInfoOpen = false },
            )
        }
        if (modelPickerOpen) {
            ModelPickerSheet(
                models = if (state.modelOptions.isNotEmpty()) {
                    state.modelOptions
                } else {
                    state.models.map { id ->
                        ChatModelOption(
                            provider = state.modelProviders[id].orEmpty(),
                            modelId = id,
                            displayName = state.modelDisplayNames[id].orEmpty(),
                        )
                    }
                },
                currentModel = state.model.takeIf { it.isNotBlank() },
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

@Composable
private fun ChatContent(
    state: AgentChatUiState,
    viewModel: AgentChatViewModel,
    menuActions: MessageMenuActions,
    onOpenSidebar: () -> Unit,
    statusBar: @Composable () -> Unit,
    onOpenModelPicker: () -> Unit = {},
    onOpenSessionInfo: () -> Unit = {},
) {
    val listState = rememberLazyListState()
    val keyboardController = LocalSoftwareKeyboardController.current
    val context = LocalContext.current
    val attachScope = rememberCoroutineScope()
    val pickImage = rememberLauncherForActivityResult(
        ActivityResultContracts.GetContent(),
    ) { uri ->
        if (uri != null) {
            attachScope.launch {
                val picked = withContext(Dispatchers.IO) { readPickedImage(context, uri) }
                if (picked != null) {
                    viewModel.addPendingAttachment(picked.first, picked.second, picked.third)
                } else {
                    viewModel.reportAttachmentError("could not read the selected image")
                }
            }
        }
    }
    // In-progress assistant tail renders in the bottom dock pinned
    // above the composer (user QA round 2: in-feed placement showed
    // streaming text over thinking/tool blocks). Dock tail-follow is
    // fixed below; feed heights stay stable while running.
    val streamingMessage = remember(state.timeline, state.running) {
        if (state.running) {
            state.timeline.filterIsInstance<ChatTimelineItem.Message>()
                .lastOrNull { it.message.streaming }
        } else {
            null
        }
    }
    val turnRows = remember(state.timeline, state.running, state.turnSummaries, streamingMessage) {
        val allRows = buildTimelineRows(state.timeline, state.running, state.turnSummaries)
        val streamingId = streamingMessage?.message?.id
        if (streamingId == null) {
            allRows
        } else {
            // Membership filter (audit Req3): drop the row only when it
            // IS the unmerged streaming message. A merged thinking
            // segment that merely CONTAINS the streaming message must
            // stay in the feed — filtering it made thinking blocks
            // vanish while streaming and pop back at finalization.
            allRows.filterNot { row ->
                row is TimelineRow.Entry &&
                    (row.entry as? ChatTimelineItem.Message)?.message?.let { message ->
                        // Hide single-part streaming rows whose thinking is
                        // blank (dock carries their text). A row carrying
                        // thinking stays visible in-feed (thinking block
                        // must not vanish until finalization — user QA);
                        // the card suppresses its text in that case.
                        message.id == streamingId && message.thinking.isBlank() && (message.text.isNotBlank() || row.thinkingParts.size <= 1)
                    } == true
            }
        }
    }
    val density = LocalDensity.current
    val stickEnterPx = remember(density) { with(density) { 160.dp.roundToPx() } }
    val stickExitPx = remember(density) { with(density) { 320.dp.roundToPx() } }
    val scrimFadePx = remember(density) { with(density) { 48.dp.roundToPx() } }
    var scrimPeakAlpha by remember(state.sessionId) { mutableFloatStateOf(0f) }
    var stickToBottom by rememberSaveable(state.sessionId) { mutableStateOf(true) }
    // Minimal follow for reverse layout: true while pinned to the
    // newest end. A user drag clears it; settling at the newest end
    // (see collector) restores it. Content growth of the index-0 row
    // never scrolls (reverse layout anchors the bottom during
    // layout); only a row-count increase snaps to index 0.
    var follow by rememberSaveable(state.sessionId) { mutableStateOf(true) }
    val isListDragged by listState.interactionSource.collectIsDraggedAsState()
    var showJumpToLatest by remember(state.sessionId) { mutableStateOf(false) }
    var unseenBelowCount by remember(state.sessionId) { mutableStateOf(0) }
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
    // Programmatic-scroll guard for the stick machine: follow/jump/send
    // scrolls set this so their own emissions never read as user intent.
    // Reference-counted: the send animation overlaps the collector's
    // follow scroll, and a plain boolean would be cleared by whichever
    // finisher runs first while the other scroll is still in flight
    // (RevScrollVmA pass-2 blocker).
    var programmaticScrollCount by remember { mutableStateOf(0) }
    suspend fun withProgrammaticScroll(block: suspend () -> Unit) {
        programmaticScrollCount++
        try {
            block()
        } finally {
            programmaticScrollCount--
        }
    }
    // Keyed by session too: the scroll states above are recreated per
    // session via remember(sessionId), but listState persists across
    // switches (ChatContent stays composed) — without the session key
    // this collector would keep writing the OLD state instances while
    // the UI reads the new ones.
    LaunchedEffect(listState, state.sessionId) {
        var prevTotal = 0
        var prevViewportHeight = 0
        snapshotFlow {
            val info = listState.layoutInfo
            // Reverse layout: index 0 is the newest row at the visual
            // bottom; visibleItemsInfo is index-ascending, so the
            // visually lowest visible row is firstOrNull().
            val bottomVisible = info.visibleItemsInfo.firstOrNull()
            val bottomItem = info.visibleItemsInfo.firstOrNull { it.index == 0 }
            val distance = if (bottomVisible == null) {
                Int.MAX_VALUE
            } else {
                (bottomVisible.offset + bottomVisible.size) - info.viewportEndOffset
            }
            val bottomDistance = if (bottomItem == null) {
                Int.MAX_VALUE
            } else {
                (bottomItem.offset + bottomItem.size) - info.viewportEndOffset
            }
            val bottomFullyVisible = bottomItem != null &&
                bottomItem.offset >= info.viewportStartOffset &&
                (bottomItem.offset + bottomItem.size) <= info.viewportEndOffset
            // Triple tail fields are unread by the collector but keep
            // snapshotFlow emissions keyed to bottom-visible movement.
            Triple(
                info.totalItemsCount,
                bottomVisible?.index == 0,
                distance,
            ) to JumpSnapshot(
                isLastItemVisible = bottomItem != null && info.totalItemsCount > 0,
                isLastItemFullyVisible = bottomFullyVisible,
                distanceFromBottomPx = bottomDistance,
                viewportHeightPx = info.viewportEndOffset - info.viewportStartOffset,
                isScrollInProgress = listState.isScrollInProgress,
                // Captured inside the snapshot (snapshot state);
                // reading live at collect time raced the layout pass.
                // Reverse layout: at the newest end = cannot scroll
                // backward toward index 0.
                atContentEnd = info.totalItemsCount > 0 && !listState.canScrollBackward,
                isProgrammaticScroll = programmaticScrollCount > 0,
                bottomVisibleIndex = bottomVisible?.index ?: -1,
                isDragged = isListDragged,
            )
        }.collect { (stickTriple, jumpSnapshot) ->
            val (total, _, _) = stickTriple
            val contentGrew = total > prevTotal
            val viewportHeight = jumpSnapshot.viewportHeightPx
            val viewportShrank = isViewportShrink(prevViewportHeight, viewportHeight)
            val viewportGrew = isViewportGrow(prevViewportHeight, viewportHeight)
            prevTotal = total
            // Previous-emission semantics (not running max): a sticky
            // peak would report shrink on every emission while the
            // floating todo bar stays visible and disable idle unpins.
            prevViewportHeight = viewportHeight
            stickToBottom = nextStickToBottom(
                prev = stickToBottom,
                distancePx = jumpSnapshot.distanceFromBottomPx,
                atContentEnd = jumpSnapshot.atContentEnd,
                hasItems = total > 0,
                isLastItemVisible = jumpSnapshot.isLastItemVisible,
                isScrollInProgress = jumpSnapshot.isScrollInProgress,
                stickEnterPx = stickEnterPx,
                stickExitPx = stickExitPx,
                programmaticScroll = jumpSnapshot.isProgrammaticScroll,
                contentGrew = contentGrew,
                viewportShrank = viewportShrank,
                viewportGrew = viewportGrew,
            )
            // Rows below the fold are indices < bottomVisibleIndex.
            unseenBelowCount = jumpSnapshot.bottomVisibleIndex.coerceAtLeast(0)
            // Follow state (minimal, reverse layout): a user drag
            // clears follow; settling at the newest end restores it.
            // While following, a row-count increase (new rows land at
            // index 0) snaps to index 0 with no animation. Growth of
            // the existing index-0 row never scrolls here:
            // reverseLayout anchors the viewport bottom during layout
            // and pushes older rows up, which is the smooth streaming
            // behaviour. The former append-shift compensation is gone:
            // LazyList anchors the viewport by the first visible item's
            // key, so prepending rows keeps the anchor with no scroll
            // at all; the compensation was a redundant approximate
            // scrollBy (priced at average row height instead of the
            // inserted rows' height), not a sign fix.
            if (jumpSnapshot.isDragged) {
                follow = false
            } else if (!jumpSnapshot.isScrollInProgress &&
                total > 0 && jumpSnapshot.atContentEnd
            ) {
                follow = true
            }
            if (contentGrew && follow && !jumpSnapshot.isProgrammaticScroll) {
                withProgrammaticScroll { listState.scrollToItem(0) }
            }
            showJumpToLatest = shouldShowJumpToLatest(
                isLastItemFullyVisible = jumpSnapshot.isLastItemFullyVisible,
                isLastItemVisible = jumpSnapshot.isLastItemVisible,
                distanceFromBottomPx = jumpSnapshot.distanceFromBottomPx,
                viewportHeightPx = jumpSnapshot.viewportHeightPx,
                totalItemsCount = total,
                isScrollInProgress = jumpSnapshot.isScrollInProgress,
                previouslyShown = showJumpToLatest,
            )
            scrimPeakAlpha = scrimPeakAlphaFor(
                distancePx = jumpSnapshot.distanceFromBottomPx,
                fadePx = scrimFadePx,
                hasItems = total > 0,
            )
        }
    }
    // Session switch: listState persists (unkeyed) while stick/follow
    // reset per session — without this the reversed list would reopen
    // at the stale numeric index instead of the newest row. Keyed by
    // sessionId, so this pins only when the session actually changes.
    // No scrollBy clamp after scrollToItem(0): in reverse layout
    // index 0 is laid out from the viewport end, so firstVisible=0
    // already sits flush at the newest end (canScrollBackward=false);
    // the extra huge backward delta was a second instant scroll the
    // layout had just settled from — visible as a bounce.
    LaunchedEffect(listState, state.sessionId) {
        snapshotFlow { listState.layoutInfo.totalItemsCount }.first { it > 0 }
        follow = true
        listState.scrollToItem(0)
    }
    // Streaming growth of the index-0 row needs no scroll calls
    // (reverse layout pushes older rows up during layout); row-count
    // growth snaps via the collector above when following, and the
    // session-open pin is the only other instant scroll. Animated
    // scrolls remain jump-pill/send only.
    val emptyLabel = stringResource(R.string.chat_empty_state)
    val connectionLostTitle = stringResource(R.string.connection_lost_title)
    val serverUnreachable = stringResource(R.string.server_unreachable)
    val retryLabel = stringResource(R.string.retry)
    val placeholder = if (state.model.isBlank()) {
        stringResource(R.string.composer_placeholder_no_model)
    } else {
        stringResource(R.string.composer_placeholder_message)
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
        } else if (error != null) {
            ErrorBannerCard(
                errorText = error,
                onDismiss = viewModel::dismissError,
                modifier = Modifier.padding(
                    horizontal = LocalAragentSpacingTokens.current.sm,
                    vertical = LocalAragentSpacingTokens.current.xs,
                ),
            )
        }
        InterruptedBanner(state)
        CorruptBanner(state)
        val topBarTitle = state.sessions.firstOrNull { it.id == state.sessionId }?.title?.trim().orEmpty()
            .ifBlank { workspaceDisplayName(state.sessionInfo.workspace) }
            .ifBlank { context.applicationInfo.loadLabel(context.packageManager).toString() }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(MaterialTheme.colorScheme.surface)
                .padding(horizontal = LocalAragentSpacingTokens.current.xxs, vertical = LocalAragentSpacingTokens.current.xxs),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = { keyboardController?.hide(); onOpenSidebar() }) {
                Icon(
                    imageVector = Icons.Outlined.Menu,
                    contentDescription = stringResource(R.string.open_menu),
                )
            }
            Text(
                text = topBarTitle,
                style = MaterialTheme.typography.titleMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        }
        Column(modifier = Modifier.weight(1f).fillMaxWidth()) {
            val todoItems = remember(state.timeline) { latestTodoItems(state.timeline) }
            if (todoItems.any { it.status == "in_progress" || it.status == "pending" || it.status == "blocked" }) {
                TodoFloatingBar(
                    items = todoItems,
                    sessionKey = state.sessionId.orEmpty(),
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = LocalAragentSpacingTokens.current.sm, top = LocalAragentSpacingTokens.current.sm, end = LocalAragentSpacingTokens.current.sm, bottom = LocalAragentSpacingTokens.current.xs),
                )
            }
            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            // Folds inside the feed keep their header fixed while the
            // body grows downward: every animation frame the fold
            // reports its height delta, and the list scrolls by the
            // same amount in the same frame (reverse layout anchors the
            // bottom, so without this the header rides the anchor up).
            // Viewport bottom (root px) for the fold expansion budget:
            // [FoldScrollCompensation.roomBelow] caps compensation to the
            // space left below the fold, and a fold at the very bottom of
            // the viewport is not compensated at all (its body stays
            // visible through the list's own bottom anchor).
            val foldViewport = remember { FoldScrollViewport() }
            val foldBottomPaddingPx = with(density) {
                LocalAragentSpacingTokens.current.sm.roundToPx()
            }
            val foldScrollCompensation = remember(listState, state.sessionId, foldBottomPaddingPx) {
                object : FoldScrollCompensation {
                    override fun compensate(deltaPx: Int): Int {
                        if (deltaPx == 0) return 0
                        if (deltaPx > 0) follow = false
                        return listState.dispatchRawDelta(deltaPx.toFloat()).roundToInt()
                    }

                    override fun roomBelow(foldBottomRootY: Int): Int {
                        val viewportBottom = foldViewport.bottomRootY
                        if (viewportBottom == FoldScrollViewport.UNKNOWN) return Int.MAX_VALUE
                        return (viewportBottom - foldBottomPaddingPx - foldBottomRootY).coerceAtLeast(0)
                    }
                }
            }
            CompositionLocalProvider(
                LocalWorkspaceRoot provides state.sessionInfo.workspace,
                LocalTickerMs provides viewModel.tickerMs,
                LocalFoldScrollCompensation provides foldScrollCompensation,
            ) {
            LazyColumn(
                state = listState,
                // Bottom-anchored feed: index 0 (newest row, passed
                // reversed below) sits at the viewport bottom; growth
                // and appends push older rows up during layout, which
                // is what makes streaming smooth (no follow scrolls).
                reverseLayout = true,
                modifier = Modifier
                    .fillMaxSize()
                    .onGloballyPositioned {
                        foldViewport.bottomRootY = it.boundsInRoot().bottom.roundToInt()
                    },
                contentPadding = PaddingValues(
                    start = LocalAragentSpacingTokens.current.sm,
                    end = LocalAragentSpacingTokens.current.sm,
                    top = LocalAragentSpacingTokens.current.sm,
                    bottom = LocalAragentSpacingTokens.current.sm,
                ),
                verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.md),
            ) {
                if (turnRows.isEmpty()) {
                    item(key = "empty-state", contentType = "empty") {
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
                                val recentTitle = session.title.trim().ifBlank {
                                    session.workspace.substringAfterLast('/').ifBlank { session.id.take(8) }
                                }
                                val recentAge = formatRelativeAge(session.lastActivityAt ?: session.createdAt)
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
                                    Text(
                                        text = listOfNotNull(recentTitle, recentAge).joinToString(" | "),
                                        style = MaterialTheme.typography.labelMedium,
                                        color = MaterialTheme.colorScheme.onSurface,
                                        maxLines = 1,
                                        modifier = Modifier.weight(1f),
                                    )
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
                items(
                    turnRows.asReversed(),
                    key = { it.key },
                    contentType = { row ->
                        when (row) {
                            is TimelineRow.Entry -> "entry"
                            is TimelineRow.TurnDigest -> "digest"
                            is TimelineRow.TurnFooter -> "footer"
                        }
                    },
                ) { row ->
                    when (row) {
                        is TimelineRow.Entry -> when (val entry = row.entry) {
                            is ChatTimelineItem.Message -> TimelineMessage(
                                message = entry.message,
                                menuActions = menuActions,
                                showTurnMeta = row.isLastAssistantText,
                                modelName = entry.message.model,
                                thinkingParts = row.thinkingParts,
                            )
                            is ChatTimelineItem.Tool -> ToolExecutionCard(
                                tool = entry.tool,
                                showTimestamp = false,
                                onStopTurn = { viewModel.cancelTurn() },
                            )
                            is ChatTimelineItem.BashResult -> Unit
                        }
                        is TimelineRow.TurnDigest -> TurnDigestRow(
                            turnKey = row.key,
                            tools = row.tools,
                            outcome = row.outcome,
                            toolCardsContent = { tools ->
                                ToolExecutionCard(
                                    tool = tools.first(),
                                    showTimestamp = false,
                                    onStopTurn = { viewModel.cancelTurn() },
                                )
                            },
                        )
                        is TimelineRow.TurnFooter -> ChatTurnFooter(summary = row.summary)
                    }
                }
            }
            }
            // Continuous fade at the feed/composer boundary: 36dp tall,
            // peak alpha exactly on the boundary (no offset step — an
            // offset leaves an uncovered band where the blend edge
            // shows as a line). Below the boundary the composer area
            // sits on the same `background` tone, so the fade reads as
            // starting inside the composer area. Peak eases with
            // snapshot distance (48dp ramp) instead of popping by mode.
            if (scrimPeakAlpha > 0f) {
                Box(
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .fillMaxWidth()
                        .height(36.dp)
                        .background(
                            Brush.verticalGradient(
                                colorStops = arrayOf(
                                    0f to Color.Transparent,
                                    0.55f to MaterialTheme.colorScheme.background.copy(alpha = 0.10f * scrimPeakAlpha),
                                    0.85f to MaterialTheme.colorScheme.background.copy(alpha = 0.34f * scrimPeakAlpha),
                                    1f to MaterialTheme.colorScheme.background.copy(alpha = 0.66f * scrimPeakAlpha),
                                ),
                            ),
                        ),
                )
            }
            if (showJumpToLatest && turnRows.isNotEmpty()) {
                val unseenBelow = unseenBelowCount
                SmallFloatingActionButton(
                    onClick = {
                        stickToBottom = true
                        follow = true
                        showJumpToLatest = false
                        attachScope.launch {
                            // Distance-proportional tween (user QA:
                            // smoother than the default spec's end-fling):
                            // ~0.45ms/px clamped to [220, 900]ms, easing out.
                            val distancePx = listState.layoutInfo.visibleItemsInfo
                                .firstOrNull()?.let { first ->
                                    first.index * (first.size.coerceAtLeast(1))
                                } ?: 0
                            val durationMs = (distancePx * 0.45f).toInt().coerceIn(220, 900)
                            withProgrammaticScroll {
                                val estimate = remainingScrollEstimatePx(listState)
                                if (estimate > 0f) {
                                    // Reverse layout: toward the newest
                                    // end (index 0) is a negative delta.
                                    listState.animateScrollBy(
                                        -estimate,
                                        androidx.compose.animation.core.tween(
                                            durationMillis = durationMs,
                                            easing = androidx.compose.animation.core.FastOutSlowInEasing,
                                        ),
                                    )
                                }
                                // Undershoot (rows taller than the
                                // visible average) snaps the rest: a huge
                                // backward delta clamps at the newest end
                                // regardless of item-offset semantics.
                                if (listState.canScrollBackward) {
                                    listState.scrollBy(-1_000_000f)
                                }
                            }
                        }
                    },
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .padding(bottom = LocalAragentSpacingTokens.current.sm),
                    containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                    contentColor = MaterialTheme.colorScheme.onSurface,
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
                    ) {
                        Icon(
                            imageVector = AragentIcons.Outlined.ArrowDownToLine,
                            contentDescription = stringResource(SharedR.string.jump_to_latest),
                        )
                        if (unseenBelow > 0) {
                            Text(
                                text = unseenBelow.toString(),
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onSurface,
                            )
                        }
                    }
                }
            }
        }
        }
        val contextPercent = state.contextPercent
        if (contextPercent != null && contextPercent >= 90) {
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
                }
                }
            }
        }
        val rateLimitDeadline = state.rateLimitDeadlineMs
        if (rateLimitDeadline != null) {
            var secondsLeft by remember(rateLimitDeadline) {
                mutableStateOf(
                    ((rateLimitDeadline - System.currentTimeMillis()) / 1000L).coerceAtLeast(0L),
                )
            }
            LaunchedEffect(rateLimitDeadline) {
                while (true) {
                    val remainingMs = rateLimitDeadline - System.currentTimeMillis()
                    if (remainingMs <= 0L) {
                        viewModel.dismissRateLimit()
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
        // Bottom streaming dock: list -> dock -> approval/ask -> composer.
        // Pinned-only (user QA): while the user reads old messages above
        // the fold, the growing dock must not shrink the feed viewport
        // and crawl over old text; jump-to-latest already signals unseen
        // content below. Dock returns when the user jumps back down.
        if (state.running && stickToBottom) {
            StreamingDock(
                streamingText = streamingMessage?.message?.text.orEmpty(),
            )
        }
        val approval = state.approval
        val approvalReceipt = state.approvalReceipt
        val ask = state.ask
        // Approval/Ask exclusivity: never two full faces. Approval wins by
        // default; tapping the folded row swaps focus to the other face.
        // While a sent receipt shows (~1.2s) it takes the head's place
        // alone — the next head/ask waits underneath, no folded rows.
        var approvalFocused by rememberSaveable(approval?.requestId, ask?.requestId) { mutableStateOf(true) }
        val pendingApprovals = state.pendingApprovals.ifEmpty { listOfNotNull(approval) }
        if (approvalReceipt != null) {
            ApprovalCard(
                approval = approvalReceipt,
                error = null,
                submitting = false,
                onRespond = {},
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
                )
            } else {
                FoldedApprovalRow(
                    approval = approval,
                    queuePosition = 1,
                    queueTotal = pendingApprovals.size,
                    onClick = { approvalFocused = true },
                )
            }
            pendingApprovals.drop(1).forEachIndexed { index, queued ->
                FoldedApprovalRow(
                    approval = queued,
                    queuePosition = index + 2,
                    queueTotal = pendingApprovals.size,
                )
            }
        }
        if (ask != null && approvalReceipt == null) {
            if (approval == null || !approvalFocused) {
                AskCard(
                    ask = ask,
                    error = state.error,
                    submitting = state.askSubmitting,
                    onRespond = viewModel::respondAsk,
                )
            } else {
                FoldedAskRow(ask = ask, onClick = { approvalFocused = false })
            }
        }
        if (state.queuedPrompts.isNotEmpty()) {
            Column(
                modifier = Modifier.padding(
                    horizontal = LocalAragentSpacingTokens.current.sm,
                    vertical = LocalAragentSpacingTokens.current.xs,
                ),
                verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
            ) {
                state.queuedPrompts.forEach { queued ->
                    QueuedPromptChip(
                        text = queued.text,
                        steering = state.running,
                        onRemove = { viewModel.dropQueuedPrompt(queued.promptId) },
                    )
                }
            }
        }
        val currentModelOption = state.modelOptions.firstOrNull {
            it.modelId == state.model || it.label == state.model || "${it.provider}/${it.modelId}" == state.model
        }
        val modelSupportsImages = currentModelOption == null ||
            currentModelOption.inputModalities.isEmpty() ||
            currentModelOption.inputModalities.any { it.equals("image", true) }
        ChatComposerCore(
            draft = state.input,
            streaming = state.running,
            enabled = state.connected && state.sessionId != null,
            sendEnabled = state.model.isNotBlank() && !state.sessionInfo.corrupt && !state.sessionBusy,
            placeholder = placeholder,
            onDraftChange = viewModel::updateInput,
            onSend = {
                // Own-message send relied on the deleted row-change animate
                // effect (VM sendMessage only mutates state): pin explicitly
                // and animate once the optimistic row lands in layout.
                stickToBottom = true
                follow = true
                val sendBaseline = turnRows.size
                val animateOnSend = !state.running
                // Arm the programmatic guard synchronously, before the
                // optimistic row lands: collector emissions between the
                // append and the animation start must not read the
                // growth as follow-eligible and instant-jump under the
                // tween (RevScrollVmA pass-2 race).
                if (animateOnSend) programmaticScrollCount++
                viewModel.sendMessage()
                if (animateOnSend) {
                    attachScope.launch {
                        try {
                            withTimeoutOrNull(2_000L) {
                                snapshotFlow { listState.layoutInfo.totalItemsCount }
                                    .first { it > sendBaseline }
                            } ?: return@launch
                            withProgrammaticScroll {
                                // One smooth action to the newest end.
                                // The former estimate-based animateScrollBy
                                // plus a clamped scrollBy snap stacked two
                                // scrolls (the send bounce); animate to item
                                // 0 directly instead — no estimate, no snap.
                                listState.animateScrollToItem(0)
                            }
                        } finally {
                            programmaticScrollCount--
                        }
                    }
                }
            },
            onAbort = viewModel::cancelTurn,
            aborting = state.cancelling,
            applyImePadding = false,
            onAttachClick = if (state.connected && state.sessionId != null && modelSupportsImages) {
                { pickImage.launch("image/*") }
            } else {
                null
            },
            hasAttachments = state.pendingAttachments.isNotEmpty(),
            attachmentStrip = {
                PendingAttachmentStrip(
                    attachments = state.pendingAttachments,
                    onRemove = viewModel::removePendingAttachment,
                )
            },
        )
        statusBar()
    }
}
/**
 * Bottom streaming dock (pinned between feed and approval/composer):
 * the in-progress assistant tail as plain last-lines text. User QA:
 * the tail must stay pinned at the very bottom above the composer.
 * No status words here: work indication lives inside the feed blocks
 * and the bottom status bar.
 */
@Composable
private fun StreamingDock(
    streamingText: String,
) {
    val tailText = remember(streamingText) { streamingTailLines(streamingText) }
    if (tailText.isNotBlank()) {
        val tailScroll = rememberScrollState()
        // One collector for the dock lifetime (no per-token restart):
        // pin to tail whenever maxValue grows; the scroll applies
        // before draw, so tokens stream without slide-then-snap.
        // maxValue is 0 before first layout — the flow emits again
        // once layout settles (earlier one-shot raced it, user QA).
        LaunchedEffect(tailScroll) {
            snapshotFlow { tailScroll.maxValue }.collect { max ->
                if (tailScroll.value != max) tailScroll.scrollTo(max)
            }
        }
        // Content-sized, capped at 320dp (no reserved gap while short
        // text streams): the dock grows with the tail and the feed's
        // reverse layout absorbs the viewport shrink smoothly. Short
        // text bottom-aligns via the Box alignment; overflow scrolls
        // inside the capped viewport via the single tail collector.
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = 320.dp)
                .padding(horizontal = LocalAragentSpacingTokens.current.sm),
            contentAlignment = Alignment.BottomStart,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(tailScroll),
            ) {
                Text(
                    text = tailText,
                    style = MaterialTheme.typography.bodyMedium,
                )
            }
        }
    }
}

/** Read a picked image off the main thread: display name and mime from
 *  the resolver, bytes bounded by the VM gate (a read failure surfaces
 *  through the same VM error path instead of vanishing). */
private fun readPickedImage(
    context: android.content.Context,
    uri: android.net.Uri,
): Triple<String, String, ByteArray>? = runCatching {
    val resolver = context.contentResolver
    var name = ""
    resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
        if (cursor.moveToFirst()) {
            val column = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            if (column >= 0) name = cursor.getString(column).orEmpty()
        }
    }
    val mime = resolver.getType(uri).orEmpty()
    val stream = resolver.openInputStream(uri) ?: return@runCatching null
    val bytes = stream.use { input ->
        val out = java.io.ByteArrayOutputStream()
        val chunk = ByteArray(8192)
        var total = 0
        while (true) {
            val read = input.read(chunk)
            if (read < 0) break
            total += read
            if (total > MAX_ATTACHMENT_BYTES) return@runCatching null
            out.write(chunk, 0, read)
        }
        out.toByteArray()
    }
    Triple(name, mime, bytes)
}.getOrNull()

/** Thumbnail strip of staged attachments above the composer, each with
 *  a remove affordance (OMP TS composer chips, adapted). */
@Composable
private fun PendingAttachmentStrip(
    attachments: List<UiAttachment>,
    onRemove: (Int) -> Unit,
) {
    if (attachments.isEmpty()) return
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.dense),
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
    ) {
        attachments.forEachIndexed { index, attachment ->
            Box {
                val bitmap by produceState<androidx.compose.ui.graphics.ImageBitmap?>(null, index, attachment.dataBase64.length, attachment.dataBase64.hashCode()) {
                    value = withContext(Dispatchers.Default) {
                        decodeChatAttachmentBitmap(attachment.dataBase64, maxPx = 256)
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

/** Compact chip for one not-yet-journaled queued prompt (steer sent
 * while a turn runs): text plus a remove X that drops it via
 * `queue.drop` and restores its text to the draft. */
@Composable
private fun QueuedPromptChip(text: String, steering: Boolean, onRemove: () -> Unit) {
    Surface(
        shape = MaterialTheme.shapes.small,
        color = MaterialTheme.colorScheme.surfaceContainer,
        contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.padding(start = LocalAragentSpacingTokens.current.md, end = LocalAragentSpacingTokens.current.xs),
        ) {
            Text(
                text = stringResource(if (steering) R.string.queued_steering_label else R.string.queued_label),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(end = LocalAragentSpacingTokens.current.xs),
            )
            Text(
                text = text,
                style = MaterialTheme.typography.bodySmall,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            IconButton(
                onClick = onRemove,
                modifier = Modifier.size(LocalAragentDimensTokens.current.touchTarget),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Close,
                    contentDescription = stringResource(R.string.queued_remove_description),
                    modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                )
            }
        }
    }
}

@Composable
private fun TimelineMessage(
    message: ChatMessage,
    menuActions: MessageMenuActions,
    showTurnMeta: Boolean = false,
    modelName: String? = null,
    thinkingParts: List<String> = emptyList(),
) {
    when (message.role) {
        "user" -> UserMessageBubble(
            message = message,
            menuActions = menuActions,
        )
        "assistant" -> AssistantMessageCard(
            message = message,
            menuActions = menuActions,
            showTurnMeta = showTurnMeta,
            modelName = modelName,
            thinkingParts = thinkingParts.ifEmpty { null },
        )
        "status", "cancel", "compaction" -> TimelineNotice(message)
        else -> AssistantMessageCard(
            message = message,
            menuActions = menuActions,
            showTurnMeta = showTurnMeta,
            modelName = modelName,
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
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .semantics { contentDescription = noticeDescription },
            verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xxs),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
            ) {
                HorizontalDivider(
                    modifier = Modifier.weight(1f),
                    color = MaterialTheme.colorScheme.outlineVariant,
                )
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                HorizontalDivider(
                    modifier = Modifier.weight(1f),
                    color = MaterialTheme.colorScheme.outlineVariant,
                )
            }
            if (message.text.isNotBlank()) {
                SelectionContainer(modifier = Modifier.fillMaxWidth()) {
                    Text(
                        text = message.text,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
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
                fontWeight = FontWeight.SemiBold,
            )
            SelectionContainer(modifier = Modifier.weight(1f)) {
                Text(
                    text = message.text,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        }
        }
    }
}

internal sealed interface TimelineRow {
    val key: String

    data class Entry(
        val entry: ChatTimelineItem,
        val isLastAssistantText: Boolean = false,
        /** Consecutive merged thinking parts for this entry (empty unless
         *  the entry carries thinking); one stripe segment per part. */
        val thinkingParts: List<String> = emptyList(),
    ) : TimelineRow {
        override val key: String get() = entry.key
    }

    data class TurnFooter(
        val lastEntryKey: String,
        val summary: ChatTurnSummary,
        val tools: List<ToolRun> = emptyList(),
    ) : TimelineRow {
        override val key: String get() = "turn-meta-$lastEntryKey"
    }

    /** Actions digest wrapper for one run of consecutive tools, placed
     *  at the run's position in the feed (live from the first tool).
     *  Uniform from tool #1 — no type/key swap at tool #2 (audit Req3). */
    data class TurnDigest(
        val turnKey: String,
        val summary: ChatTurnSummary,
        val tools: List<ToolRun>,
        /** Settled turn outcome drives the cancelled indicator/square
         *  (audit Req8: per-tool any-match false-positives on
         *  steering-skipped mid-turn tools). */
        val outcome: ChatTurnOutcome = ChatTurnOutcome.Completed,
    ) : TimelineRow {
        override val key: String get() = "turn-digest-$turnKey"
    }

}

private data class TodoUiItem(val content: String, val status: String, val phase: String = "", val phaseIndex: Int = 0, val blocker: String = "")

private fun latestTodoItems(timeline: List<ChatTimelineItem>): List<TodoUiItem> {
    val tool = timeline.lastOrNull {
        it is ChatTimelineItem.Tool &&
            it.tool.name.equals("todo", ignoreCase = true) &&
            !it.tool.running &&
            (it.tool.output.isNotBlank() || it.tool.detailsJson.isNotBlank())
    } as? ChatTimelineItem.Tool ?: return emptyList()
    val fromDetails = tool.tool.detailsJson.takeIf { it.isNotBlank() }?.let { text ->
        runCatching { Json.parseToJsonElement(text) as? JsonObject }.getOrNull()
    }?.takeIf { it["phases"] is JsonArray }
    val root = fromDetails ?: run {
        val start = tool.tool.output.indexOf('{')
        val end = tool.tool.output.lastIndexOf('}')
        if (start < 0 || end <= start) return emptyList()
        runCatching {
            Json.parseToJsonElement(tool.tool.output.substring(start, end + 1)) as? JsonObject
        }.getOrNull() ?: return emptyList()
    }
    val phases = root["phases"] as? JsonArray ?: return emptyList()
    val result = ArrayList<TodoUiItem>()
    for ((phaseIndex, phase) in phases.withIndex()) {
        val phaseObject = phase as? JsonObject ?: continue
        val phaseName = (phaseObject["name"] as? JsonPrimitive)?.contentOrNull ?: ""
        val tasks = phaseObject["tasks"] as? JsonArray ?: continue
        for (task in tasks) {
            val obj = task as? JsonObject ?: continue
            val content = (obj["content"] as? JsonPrimitive)?.contentOrNull
                ?.takeIf { it.isNotBlank() } ?: continue
            val status = (obj["status"] as? JsonPrimitive)?.contentOrNull ?: "pending"
            val blocker = (obj["blocker"] as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() } ?: ""
            result += TodoUiItem(content = content, status = status, phase = phaseName, phaseIndex = phaseIndex, blocker = blocker)
        }
    }
    return result
}




@Composable
private fun InterruptedBanner(state: AgentChatUiState) {
    val calls = state.sessionInfo.interruptedCalls
    val turns = state.sessionInfo.interruptedTurns
    var dismissed by remember(state.sessionId, calls, turns) { mutableStateOf(false) }
    if ((calls > 0 || turns > 0) && !dismissed) {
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
                IconButton(onClick = { dismissed = true }) {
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

@Composable
private fun TodoFloatingBar(items: List<TodoUiItem>, sessionKey: String = "", modifier: Modifier = Modifier) {
    // Collapsed: summary row (current item + done/total). Expanded:
    // the full per-item list from the source todo card (see
    // latestTodoItems) inside this same bar. The button only exists
    // when there is more than the summary shows (items.size > 1).
    var listExpanded by rememberSaveable(sessionKey) { mutableStateOf(false) }
    val canExpand = items.size > 1
    val current = items.firstOrNull { it.status == "in_progress" }
        ?: items.firstOrNull { it.status == "blocked" }
        ?: items.firstOrNull { it.status == "pending" }
    val doneCount = items.count { it.status == "completed" || it.status == "abandoned" }
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = MaterialTheme.shapes.small,
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            // Summary row: whole-row tap toggles (user QA) AND the button
            // toggles — both affordances on one 40dp-min row.
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 40.dp)
                    .clickable { if (canExpand) listExpanded = !listExpanded }
                    .padding(horizontal = LocalAragentSpacingTokens.current.md, vertical = LocalAragentSpacingTokens.current.xxs),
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
                if (canExpand) {
                    val toggleDescription = stringResource(if (listExpanded) R.string.chat_todo_collapse else R.string.chat_todo_expand)
                    IconButton(
                        onClick = { listExpanded = !listExpanded },
                        modifier = Modifier.size(40.dp),
                    ) {
                        ChevronGlyph(
                            expanded = listExpanded,
                            modifier = Modifier.semantics { contentDescription = toggleDescription },
                        )
                    }
                }
            }
            if (listExpanded && canExpand) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 248.dp)
                        .verticalScroll(rememberScrollState())
                        .padding(bottom = LocalAragentSpacingTokens.current.sm),
                ) {
                    items.forEach { item ->
                        // Summary-surface states: done dimmed, pending
                        // dimmer, in_progress bright, blocked bright
                        // with an error glyph (no strikethrough here —
                        // the timeline todo card owns that treatment).
                        val itemColor = when (item.status) {
                            "in_progress", "blocked" -> MaterialTheme.colorScheme.onSurface
                            "completed", "abandoned" -> MaterialTheme.colorScheme.onSurfaceVariant
                            else -> MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.6f)
                        }
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = LocalAragentSpacingTokens.current.md, vertical = LocalAragentSpacingTokens.current.xs),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
                        ) {
                            TodoStatusIcon(status = item.status)
                            Text(
                                text = if (item.blocker.isNotBlank()) "${item.content} — ${item.blocker}" else item.content,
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
}

/** One layout snapshot for jump-pill decisions (reverse layout):
 *  whether the newest item (index 0, visual bottom) is at all visible
 *  / fully visible, its distance past the viewport end, and the
 *  viewport height — all from `layoutInfo` in one pass. Field names
 *  keep "last item" = newest-row semantics post-inversion. */
private data class JumpSnapshot(
    val isLastItemVisible: Boolean,
    val isLastItemFullyVisible: Boolean,
    val distanceFromBottomPx: Int,
    val viewportHeightPx: Int,
    val isScrollInProgress: Boolean = false,
    /** Captured inside the snapshotFlow (snapshot state): newest end
     *  at emission time. Reading listState.canScrollBackward live at
     *  collect time raced the layout pass (audit Req3 cause 3). */
    val atContentEnd: Boolean = false,
    /** Programmatic-scroll flag captured inside the snapshot: the
     *  collector must not read it live after jump/send finally-blocks
     *  already reset it (conflated emission race). */
    val isProgrammaticScroll: Boolean = false,
    /** Index of the visually lowest laid-out visible item (-1 when
     *  none); in reverse layout that is the minimum visible index.
     *  The jump pill derives unseen-below from this snapshot state
     *  instead of reading layoutInfo during composition: unseen rows
     *  are indices below it. */
    val bottomVisibleIndex: Int = -1,
    /** User-drag flag captured inside the snapshot: drives the
     *  follow machine (drag clears follow) without reading live
     *  interaction state at collect time. */
    val isDragged: Boolean = false,
)

/**
 * Jump-to-latest pill visibility with hysteresis. Root cause of pill
 * jitter at the list end: the old predicate keyed on "last item any part
 * visible", which flaps frame-to-frame while a fast fling crosses the
 * viewport edge (visible -> hidden -> visible). Fix: key on the last
 * item being *fully* visible, hold the previous state while a scroll is
 * in progress, and use a lower hide threshold once shown (quarter
 * viewport) than the show threshold (full viewport).
 */
internal fun shouldShowJumpToLatest(
    isLastItemFullyVisible: Boolean,
    isLastItemVisible: Boolean,
    distanceFromBottomPx: Int,
    viewportHeightPx: Int,
    totalItemsCount: Int,
    isScrollInProgress: Boolean = false,
    previouslyShown: Boolean = false,
): Boolean {
    if (viewportHeightPx <= 0 || totalItemsCount <= 0) return false
    if (isScrollInProgress) return previouslyShown
    if (isLastItemFullyVisible) return false
    val distance = distanceFromBottomPx.coerceAtLeast(0)
    val showThresholdPx = if (previouslyShown) viewportHeightPx / 4 else viewportHeightPx
    return !isLastItemVisible || distance > showThresholdPx
}

/**
 * Stick-to-bottom pinned machine, evaluated on every scroll snapshot.
 * Rules (audit Req3, second pass):
 * - empty -> false.
 * - Viewport growth ([viewportGrew]: streaming dock hides on unpin,
 *   floating bars leave) preserves [prev] BEFORE proximity checks —
 *   layout alone must never re-pin (or unpin), including mid-drag
 *   emissions where proximity would otherwise win.
 * - Otherwise at content end -> true; distance <= enter -> true.
 * - Explicit user scroll (not programmatic) beyond ENTER clears the
 *   pin immediately — a drag ending in the dead zone must rest where
 *   the user left it (no snap-back yank on the next emission).
 * - Otherwise (idle snapshot): keep [prev] — in-place growth of the
 *   last row (streaming output, appended rows) must never unpin.
 *   Only an explicit user scroll unpins; proximity/at-end pins.
 * [isLastItemVisible], [stickExitPx], [contentGrew] and
 * [viewportShrank] are retained compatibility parameters
 * (pre-idle-semantics callers/tests); the idle path no longer
 * reads them (their old guard returned [prev], as idle does).
 */
internal fun nextStickToBottom(
    prev: Boolean,
    distancePx: Int,
    atContentEnd: Boolean,
    hasItems: Boolean,
    isLastItemVisible: Boolean = true,
    isScrollInProgress: Boolean = false,
    stickEnterPx: Int,
    stickExitPx: Int,
    programmaticScroll: Boolean = false,
    contentGrew: Boolean = false,
    viewportShrank: Boolean = false,
    viewportGrew: Boolean = false,
): Boolean {
    if (!hasItems) return false
    val userScrolling = isScrollInProgress && !programmaticScroll
    // Viewport growth (streaming dock hides when the user unpins)
    // drops distance/atContentEnd by layout alone — preserving prev
    // prevents a dock-induced re-pin yank back to the bottom. The
    // guard must precede proximity checks AND apply during active
    // drags: the growth emission typically arrives mid-drag, where
    // atContentEnd/distance<=enter would otherwise re-pin first.
    if (viewportGrew) return prev
    if (atContentEnd) return true
    if (distancePx <= stickEnterPx) return true
    if (userScrolling) return false
    // in place (streaming tool output, merged thinking) pushes
    // distance past exit without any user intent; only an active
    // user scroll unpins (above).
    return prev
}

/** Continuous fade peak for the composer scrim: 0 at the bottom,
 *  ramps to 1 over [fadePx] of distance-from-bottom. Drives the
 *  gradient alpha so pinned↔scrolled transitions ease instead of
 *  popping the gradient in/out. */
internal fun scrimPeakAlphaFor(distancePx: Int, fadePx: Int, hasItems: Boolean): Float {
    if (!hasItems || fadePx <= 0) return 0f
    val t = (distancePx.coerceAtLeast(0).toFloat() / fadePx.toFloat()).coerceIn(0f, 1f)
    return t * t * (3f - 2f * t)
}

/** True when the viewport shrank since the previous emission.
 *  [prevHeightPx] <= 0 (first emission) never counts as shrink. */
internal fun isViewportShrink(prevHeightPx: Int, heightPx: Int): Boolean =
    prevHeightPx > 0 && heightPx < prevHeightPx

/** True when the viewport grew since the previous emission.
 *  [prevHeightPx] <= 0 (first emission) never counts as growth. */
internal fun isViewportGrow(prevHeightPx: Int, heightPx: Int): Boolean =
    prevHeightPx > 0 && heightPx > prevHeightPx

/** Estimated px still below the viewport (reverse layout): the
 *  partially visible bottom row's overflow past the viewport end
 *  plus unseen rows below it (indices smaller than the bottom-most
 *  visible index) at the average visible row height.
 *  Used as the `animateScrollBy` magnitude toward the newest end —
 *  the interpolation must run 0→distance, so a huge sentinel value
 *  would spend the whole scroll on the first frame. Overshoot
 *  clamps at the content end. */
internal fun remainingScrollEstimatePx(
    listState: androidx.compose.foundation.lazy.LazyListState,
): Float {
    val info = listState.layoutInfo
    val bottomVisible = info.visibleItemsInfo.firstOrNull() ?: return 0f
    val avgSize = info.visibleItemsInfo.map { it.size }.average().toFloat().coerceAtLeast(1f)
    return remainingScrollEstimatePx(
        bottomVisibleIndex = bottomVisible.index,
        bottomVisibleSize = bottomVisible.size,
        bottomVisibleOffset = bottomVisible.offset,
        viewportEndOffset = info.viewportEndOffset,
        avgVisibleSizePx = avgSize,
    )
}

/** Pure core of [remainingScrollEstimatePx]: partially visible bottom
 *  row overflow plus unseen rows below at the average visible height. */
internal fun remainingScrollEstimatePx(
    bottomVisibleIndex: Int,
    bottomVisibleSize: Int,
    bottomVisibleOffset: Int,
    viewportEndOffset: Int,
    avgVisibleSizePx: Float,
): Float {
    val partial = (bottomVisibleOffset + bottomVisibleSize - viewportEndOffset).coerceAtLeast(0)
    val unseen = bottomVisibleIndex.coerceAtLeast(0)
    return partial + unseen * avgVisibleSizePx
}

/** Last [maxLines] logical lines of [text], joined with `\n` (dock tail). */
internal fun streamingTailLines(text: String, maxLines: Int = 12): String {
    if (text.isEmpty() || maxLines <= 0) return ""
    val lines = text.lines().let { if (it.lastOrNull() == "") it.dropLast(1) else it }
    return lines.takeLast(maxLines).joinToString("\n")
}


/** True when a working->idle transition after a long turn (>=30s) should
 *  play the completion haptic. */
internal fun shouldPlayCompletionHaptic(workingStartedAtMs: Long?, nowMs: Long): Boolean {
    val startedAtMs = workingStartedAtMs ?: return false
    return nowMs - startedAtMs >= 30_000L
}
/** One timeline entry after consecutive-thinking merging, with the
 *  thinking parts (one stripe segment each) it carries. */
internal data class ThinkingSegment(
    val entry: ChatTimelineItem,
    val thinkingParts: List<String> = emptyList(),
)

private fun ChatTimelineItem.isThinkingOnlyEntry(): Boolean {
    val message = (this as? ChatTimelineItem.Message)?.message ?: return false
    return message.role == "assistant" && message.thinking.isNotBlank() && message.text.isBlank()
}

/**
 * Tool-run grouping: maximal runs of consecutive tool entries. Thinking-only
 * entries are skipped (non-breaking, not part of a run); any other entry
 * (assistant text included) breaks the run. Returns entry indices per run.
 */
internal fun toolRunIndices(entries: List<ChatTimelineItem>): List<List<Int>> {
    val runs = ArrayList<List<Int>>()
    val current = ArrayList<Int>()
    fun flush() {
        if (current.isNotEmpty()) {
            runs += current.toList()
            current.clear()
        }
    }
    entries.forEachIndexed { index, entry ->
        when {
            entry is ChatTimelineItem.Tool -> current += index
            entry.isThinkingOnlyEntry() -> Unit
            else -> flush()
        }
    }
    flush()
    return runs
}

/**
 * Merges consecutive thinking-only assistant messages into one entry whose
 * [ChatMessage.thinking] joins the parts with a blank line; the parts list
 * is preserved per segment for per-part rendering (stripes). Non-thinking
 * entries keep their own single thinking part (if any) on their segment.
 */
internal fun mergeConsecutiveThinking(entries: List<ChatTimelineItem>): List<ThinkingSegment> {
    val out = ArrayList<ThinkingSegment>(entries.size)
    // Thinking-only entries merge into ONE segment per text-delimited
    // phase: tool entries do not break the merge (a tool-heavy turn
    // otherwise spawns a thinking block per step). The merged segment
    // stays at the first thinking entry's position and keeps growing
    // in place as later thinking-only entries arrive. Assistant or
    // user text breaks the phase (reasoning after an answer is a new
    // phase with its own block).
    val pendingMessages = ArrayList<ChatMessage>()
    var pendingIndex = -1
    fun addThinking(message: ChatMessage) {
        pendingMessages += message
        val segment = ThinkingSegment(
            ChatTimelineItem.Message(mergeThinkingMessages(pendingMessages)),
            pendingMessages.map { it.thinking },
        )
        if (pendingIndex >= 0) {
            out[pendingIndex] = segment
        } else {
            pendingIndex = out.size
            out += segment
        }
    }
    for (entry in entries) {
        when {
            entry.isThinkingOnlyEntry() -> addThinking((entry as ChatTimelineItem.Message).message)
            entry is ChatTimelineItem.Tool -> {
                out += ThinkingSegment(entry, emptyList())
            }
            else -> {
                pendingMessages.clear()
                pendingIndex = -1
                val thinking = (entry as? ChatTimelineItem.Message)?.message?.thinking
                out += ThinkingSegment(entry, if (!thinking.isNullOrBlank()) listOf(thinking) else emptyList())
            }
        }
    }
    return out
}

private fun mergeThinkingMessages(messages: List<ChatMessage>): ChatMessage {
    if (messages.size == 1) return messages.first()
    val first = messages.first()
    fun sumLong(select: (ChatMessage) -> Long?): Long? {
        var acc: Long? = null
        for (message in messages) {
            val value = select(message)
            if (value != null) acc = (acc ?: 0L) + value
        }
        return acc
    }
    fun sumDouble(select: (ChatMessage) -> Double?): Double? {
        var acc: Double? = null
        for (message in messages) {
            val value = select(message)
            if (value != null) acc = (acc ?: 0.0) + value
        }
        return acc
    }
    // Phase-stable identity: ALWAYS the first message id. The feed
    // filters by membership (thinkingParts size), never by this id,
    // so the LazyColumn key must not flip first→streaming→first as
    // deltas land (that disposed/recreated the row = flicker and
    // lost ThinkingBlock saveable state).
    return first.copy(
        text = "",
        thinking = messages.joinToString("\n\n") { it.thinking },
        streaming = messages.any { it.streaming },
        tokensIn = sumLong { it.tokensIn },
        tokensOut = sumLong { it.tokensOut },
        cacheRead = sumLong { it.cacheRead },
        cacheWrite = sumLong { it.cacheWrite },
        durationMs = sumLong { it.durationMs },
        tokensPerSecond = null,
        ttftMs = messages.firstNotNullOfOrNull { it.ttftMs },
        cost = sumDouble { it.cost },
        premiumRequests = sumLong { it.premiumRequests },
        stopReason = messages.lastOrNull { it.stopReason != null }?.stopReason,
        errorMessage = messages.lastOrNull { it.errorMessage != null }?.errorMessage,
        turnId = messages.firstOrNull { it.turnId.isNotBlank() }?.turnId.orEmpty(),
        model = messages.firstNotNullOfOrNull { it.model?.takeIf { model -> model.isNotBlank() } },
        attachments = messages.flatMap { it.attachments },
    )
}
/**
 * Splits a flat timeline into turns beginning at each user message. A turn's
 * metadata footer is emitted after its last entry once the turn is inactive.
 * Leading non-user entries share a leading turn so replayed/legacy timelines
 * still show their metadata.
 */
internal fun buildTimelineRows(
    timeline: List<ChatTimelineItem>,
    running: Boolean,
    summaries: List<UiTurnSummary> = emptyList(),
): List<TimelineRow> {
    if (timeline.isEmpty()) return emptyList()
    val turns = ArrayList<MutableList<ChatTimelineItem>>()
    var current = ArrayList<ChatTimelineItem>()
    for (entry in timeline) {
        val startsTurn = entry is ChatTimelineItem.Message && entry.message.role == "user"
        if (startsTurn && current.isNotEmpty()) {
            val segmentTurnId = current.firstOrNull {
                it is ChatTimelineItem.Message && it.message.role == "user"
            }?.let { (it as ChatTimelineItem.Message).message.turnId }.orEmpty()
            val entryTurnId = (entry as? ChatTimelineItem.Message)?.message?.turnId.orEmpty()
            // An absorbed steer journals its user.message into the running
            // turn (same turnId): it continues the segment instead of
            // splitting a new footer. Blank ids (legacy/optimistic) split
            // as before.
            if (
                segmentTurnId.isBlank() ||
                entryTurnId.isBlank() ||
                entryTurnId != segmentTurnId
            ) {
                turns += current
                current = ArrayList()
            }
        }
        current += entry
    }
    if (current.isNotEmpty()) turns += current
    val rows = ArrayList<TimelineRow>(timeline.size + turns.size)
    turns.forEachIndexed { index, turn ->
        val active = running && index == turns.lastIndex
        val merged = mergeConsecutiveThinking(turn)
        val entries = merged.map { it.entry }
        val lastAssistantTextIndex = if (active) {
            -1
        } else {
            entries.indices.lastOrNull { entryIndex ->
                val candidate = entries[entryIndex] as? ChatTimelineItem.Message ?: return@lastOrNull false
                candidate.message.isAssistantTurnMessage() &&
                    candidate.message.text.isNotBlank() &&
                    !candidate.message.streaming
            } ?: -1
        }
        val backend = if (active) null else turn.firstOrNull {
            it is ChatTimelineItem.Message && it.message.role == "user"
        }?.let { (it as ChatTimelineItem.Message).message.turnId }
            ?.takeIf { it.isNotBlank() }
            ?.let { tid -> summaries.firstOrNull { it.turnId == tid } }
        val segmentSummary = if (active) null else summarizeTurn(turn, backend)
        val segmentTools = turn.filterIsInstance<ChatTimelineItem.Tool>().map { it.tool }
        // Actions runs: consecutive tools (thinking-only entries do not
        // break a run; assistant text does). Digest wrapper from tool #1
        // (audit Req3): the old >=2 collapse swapped row type/key when
        // the second tool arrived, destroying card #1 = flicker.
        val runs = toolRunIndices(entries).filter { it.isNotEmpty() }
        val digestByFirst = runs.associateBy { run -> run.first() }
        val swallowed = runs.flatten().toSet()
        entries.forEachIndexed { i, entry ->
            digestByFirst[i]?.let { runIndices ->
                val tools = runIndices.map { runIndex ->
                    (entries[runIndex] as ChatTimelineItem.Tool).tool
                }
                rows += TimelineRow.TurnDigest(
                    turnKey = tools.first().id,
                    summary = segmentSummary ?: ChatTurnSummary(),
                    tools = tools,
                    outcome = segmentSummary?.outcome ?: ChatTurnOutcome.Completed,
                )
            }
            if (i !in swallowed) {
                rows += TimelineRow.Entry(
                    entry,
                    isLastAssistantText = i == lastAssistantTextIndex,
                    thinkingParts = merged[i].thinkingParts,
                )
            }
        }
        if (!active) {
            segmentSummary?.let { summary ->
                rows += TimelineRow.TurnFooter(
                    turn.last().key,
                    summary,
                    tools = segmentTools,
                )
            }
        }
    }
    return rows
}

private fun summarizeTurn(entries: List<ChatTimelineItem>, backend: UiTurnSummary? = null): ChatTurnSummary? {
    var startedAt: Long? = null
    var finishedAt: Long? = null
    var hasAssistant = false
    var hasFailed = false
    var hasCancelled = false
    var hasInterrupted = false
    var tokensIn: Long? = null
    var tokensOut: Long? = null
    var cacheRead: Long? = null
    var cacheWrite: Long? = null
    var requestDurationMs: Long? = null
    var cost: Double? = null
    var premiumRequests: Long? = null
    fun record(ts: Long?) {
        if (ts == null || ts <= 0L) return
        val start = startedAt
        if (start == null || ts < start) startedAt = ts
        val finish = finishedAt
        if (finish == null || ts > finish) finishedAt = ts
    }
    for (entry in entries) {
        when (entry) {
            is ChatTimelineItem.Message -> {
                val message = entry.message
                record(message.createdAt)
                when {
                    message.role == "status" -> hasFailed = true
                    message.role == "cancel" -> {
                        if (message.text.startsWith("interrupted", ignoreCase = true)) {
                            hasInterrupted = true
                        } else {
                            hasCancelled = true
                        }
                    }
                    message.isAssistantTurnMessage() -> {
                        hasAssistant = true
                        if (message.errorMessage != null || message.stopReason == "error") {
                            hasFailed = true
                        }
                        message.tokensIn?.let { tokensIn = (tokensIn ?: 0L) + it }
                        message.tokensOut?.let { tokensOut = (tokensOut ?: 0L) + it }
                        message.cacheRead?.let { cacheRead = (cacheRead ?: 0L) + it }
                        message.cacheWrite?.let { cacheWrite = (cacheWrite ?: 0L) + it }
                        message.durationMs?.let { requestDurationMs = (requestDurationMs ?: 0L) + it }
                        message.cost?.let { cost = (cost ?: 0.0) + it }
                        message.premiumRequests?.let { premiumRequests = (premiumRequests ?: 0L) + it }
                    }
                }
            }
            is ChatTimelineItem.Tool -> {
                record(entry.tool.createdAt)
                record(entry.tool.finishedAt)
            }
            is ChatTimelineItem.BashResult -> Unit
        }
    }
    if (!hasAssistant && startedAt == null && finishedAt == null) return null
    val outcome = backend?.let { summary ->
        when (summary.status) {
            "completed" -> ChatTurnOutcome.Completed
            "failed" -> ChatTurnOutcome.Failed
            "cancelled" -> ChatTurnOutcome.Cancelled
            "interrupted" -> ChatTurnOutcome.Interrupted
            else -> null
        }
    } ?: when {
        hasFailed -> ChatTurnOutcome.Failed
        hasInterrupted -> ChatTurnOutcome.Interrupted
        hasCancelled -> ChatTurnOutcome.Cancelled
        else -> ChatTurnOutcome.Completed
    }
    return ChatTurnSummary(
        startedAt = backend?.startedAt ?: startedAt,
        finishedAt = backend?.finishedAt ?: finishedAt,
        hasAssistant = hasAssistant,
        tokensIn = backend?.tokensIn ?: tokensIn,
        tokensOut = backend?.tokensOut ?: tokensOut,
        cacheRead = backend?.cacheReadTokens ?: cacheRead,
        cacheWrite = backend?.cacheWriteTokens ?: cacheWrite,
        requestDurationMs = backend?.durationMs ?: requestDurationMs,
        cost = backend?.cost ?: cost,
        premiumRequests = backend?.premiumRequests ?: premiumRequests,
        outcome = outcome,
    )
}

private fun ChatMessage.isAssistantTurnMessage(): Boolean =
    role != "user" && role != "status" && role != "cancel" && role != "compaction"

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

private val sessionTimeFormatter: java.time.format.DateTimeFormatter =
    java.time.format.DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm")

internal fun formatSessionTime(createdAt: Long?): String? {
    if (createdAt == null || createdAt <= 0L) return null
    return runCatching {
        sessionTimeFormatter
            .withLocale(java.util.Locale.getDefault())
            .format(java.time.Instant.ofEpochMilli(createdAt).atZone(java.time.ZoneId.systemDefault()))
    }.getOrDefault(createdAt.toString())
}

internal fun formatSessionSize(bytes: Long?): String? {
    if (bytes == null || bytes < 0L) return null
    if (bytes < 1024L) return "$bytes B"
    val units = arrayOf("KB", "MB", "GB")
    var value = bytes.toDouble()
    var unitIndex = 0
    while (value >= 1024.0 && unitIndex < units.lastIndex) {
        value /= 1024.0
        unitIndex++
    }
    return String.format(java.util.Locale.getDefault(), "%.1f %s", value, units[unitIndex])
}

/** Compact relative age in the OMP resume-list style: now, 2m, 1h, 5d, 1w. */
internal fun formatRelativeAge(timestampMs: Long?, nowMs: Long = System.currentTimeMillis()): String? {
    if (timestampMs == null || timestampMs <= 0L) return null
    val diffMs = (nowMs - timestampMs).coerceAtLeast(0L)
    val minutes = diffMs / 60_000L
    val hours = minutes / 60L
    val days = hours / 24L
    val weeks = days / 7L
    return when {
        minutes < 1L -> "now"
        minutes < 60L -> "${minutes}m"
        hours < 24L -> "${hours}h"
        days < 7L -> "${days}d"
        weeks < 10L -> "${weeks}w"
        else -> formatSessionTime(timestampMs) ?: "${days}d"
    }
}

/** Root-coordinate bottom of the chat list viewport: written from layout
 *  callbacks and read from fold animation effects only (plain holder, no
 *  snapshot state). */
private class FoldScrollViewport {
    var bottomRootY: Int = UNKNOWN

    companion object {
        const val UNKNOWN = Int.MIN_VALUE
    }
}
