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
import androidx.compose.foundation.lazy.itemsIndexed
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
import dev.aragent.core.chatui.DigestToolRow
import dev.aragent.core.chatui.TurnDigestHeaderRow
import dev.aragent.core.chatui.StandaloneToolCard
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
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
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
import java.util.Date
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.aragent.core.chatui.AssistantMessageCard
import dev.aragent.core.chatui.ChevronGlyph
import dev.aragent.core.chatui.ChatComposerCore
import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatModelOption
import dev.aragent.core.chatui.ChatStatusBar
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ChatTurnFooter
import dev.aragent.core.chatui.LocalWorkspaceRoot
import dev.aragent.core.chatui.LocalTickerMs
import dev.aragent.core.chatui.MessageMenuActions
import dev.aragent.core.chatui.ModelPickerSheet
import dev.aragent.core.chatui.ToolExecutionCard
import dev.aragent.core.chatui.UserMessageBubble
import dev.aragent.core.chatui.R as SharedR
import dev.aragent.core.ui.LeftStripe
import dev.aragent.core.ui.AragentAlpha
import dev.aragent.core.ui.formatRelativeAge
import dev.aragent.core.ui.stripeAwareShape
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
import dev.aragent.core.ui.AragentDimens
import dev.aragent.core.ui.AragentStripeColors
import dev.aragent.core.ui.LocalBlockMaxHeight
import dev.aragent.core.ui.LocalAragentStripeColors
import dev.aragent.core.ui.normalizedFontWeight
import dev.aragent.core.ui.systemFontWeightAdjustment
import androidx.compose.ui.unit.Dp

@Composable
fun AgentChatScreen(
    viewModel: AgentChatViewModel,
    blockMaxHeight: Dp = AragentDimens.Default.blockMaxHeight,
    /** Overrides the theme's vertical-stripe palette; null keeps the
     *  [AragentTheme] default. Future settings pass their values here. */
    stripeColors: AragentStripeColors? = null,
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    var modelPickerOpen by rememberSaveable { mutableStateOf(false) }
    var sessionInfoOpen by rememberSaveable { mutableStateOf(false) }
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
    val resolvedStripeColors = stripeColors ?: LocalAragentStripeColors.current
    CompositionLocalProvider(
        LocalBlockMaxHeight provides blockMaxHeight,
        LocalAragentStripeColors provides resolvedStripeColors,
    ) {
    ModalNavigationDrawer(
        drawerState = drawerState,
        gesturesEnabled = state.destination != AppDestination.Providers && !state.connecting,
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
        BackHandler(enabled = state.destination == AppDestination.Providers) {
            viewModel.closeProviders()
        }
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .consumeWindowInsets(padding)
                .imePadding(),
        ) {
            if (state.destination == AppDestination.Providers) {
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
                    else -> ChatContent(
                        state = state,
                        viewModel = viewModel,
                        menuActions = menuActions,
                        onOpenSidebar = {
                            scope.launch { drawerState.open() }
                        },
                        onOpenModelPicker = { modelPickerOpen = true },
                        onOpenSessionInfo = { sessionInfoOpen = true },
                        otherSheetOpen = modelPickerOpen || sessionInfoOpen,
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
                                contextUsedTokens = state.contextUsedTokens,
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
        if (state.destination == AppDestination.Sessions) {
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
                            provider = "",
                            modelId = id,
                            displayName = "",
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
    otherSheetOpen: Boolean = false,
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
            // Single backward pass (the streaming bubble is the
            // last streaming row): no filtered copy of every
            // message on each delta.
            state.timeline.lastOrNull { entry ->
                entry is ChatTimelineItem.Message && entry.message.streaming
            } as? ChatTimelineItem.Message
        } else {
            null
        }
    }
    // streamingMessage is derived from timeline+running (its own
    // remember keys above), so it needs no separate key here.
    val turnRows = remember(state.timeline, state.running, state.turnSummaries) {
        // The streaming row drops out only once it carries plain
        // text (the dock below the feed carries the text tail, so
        // the row and its thinking block must not linger at the
        // turn top); settled thinking/operations blocks of the
        // active turn above it hide with it, so they cannot ride
        // up against the top bar or collide with the dock as the
        // dock grows. Thinking-only streaming and merged
        // thinking-only rows stay visible, and finalized rows —
        // with every hidden block back in chronological place —
        // reappear at turn end.
        buildTimelineRows(state.timeline, state.running, state.turnSummaries)
            .withoutStreamingTextRow(streamingMessage?.message?.id)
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
    val visibleRows = remember(turnRows, expandedDigestKeys) {
        turnRows.visibleDigestRows(expandedDigestKeys)
    }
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
    val stickEnterPx = remember(density) { with(density) { 160.dp.roundToPx() } }
    val scrimFadePx = remember(density) { with(density) { 48.dp.roundToPx() } }
    var scrimPeakAlpha by remember(state.sessionId) { mutableFloatStateOf(0f) }
    // Minimal follow for reverse layout: true while pinned to the
    // newest end. A user drag clears it; settling at the newest end
    // (see collector) restores it. Data-revision changes (not row
    // count) snap to index 0 while following; growth of the
    // index-0 row never scrolls (reverse layout anchors the
    // bottom during layout).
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
    // Programmatic-scroll guard for the follow machine: follow/jump/send
    // scrolls set this so their own emissions never read as user intent.
    // Reference-counted: the send animation overlaps the collector's
    // follow scroll, and a plain boolean would be cleared by whichever
    // finisher runs first while the other scroll is still in flight
    // (RevScrollVmA pass-2 blocker).
    val programmaticScrollGuard = remember { ProgrammaticScrollGuard() }
    // Follow snap on DATA revision, not row count: expansion and
    // collapse change the visible row count without touching the
    // timeline, so they never reach this effect. Reset per session
    // (null = no baseline yet; the session-open pin below scrolls).
    // The revision itself excludes turn-end flips (see
    // timelineDataRevision), and the running gate keeps any other
    // idle-time revision change (late summary, finalized-append
    // sync) from snapping either: at turn end the dock hands its
    // text back to the feed card and the reversed list's key
    // anchor keeps the visible content where it is — no instant
    // refocus to the very bottom. The jump pill remains the way
    // to the newest end from there.
    var prevDataRevision by remember(state.sessionId) { mutableStateOf<Long?>(null) }
    LaunchedEffect(dataRevision) {
        val prev = prevDataRevision
        prevDataRevision = dataRevision
        if (
            shouldSnapFollowOnRevision(
                prevRevision = prev,
                newRevision = dataRevision,
                follow = follow,
                running = state.running,
                programmaticScroll = programmaticScrollGuard.isProgrammatic,
            )
        ) {
            programmaticScrollGuard.withProgrammaticScroll { listState.scrollToItem(0) }
        }
    }
    // Keyed by session too: the scroll states above are recreated per
    // session via remember(sessionId), but listState persists across
    // switches (ChatContent stays composed) — without the session key
    // this collector would keep writing the OLD state instances while
    // the UI reads the new ones.
    LaunchedEffect(listState, state.sessionId) {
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
                isProgrammaticScroll = programmaticScrollGuard.isProgrammatic,
                bottomVisibleIndex = bottomVisible?.index ?: -1,
                isDragged = isListDragged,
            )
        }.collect { (stickTriple, jumpSnapshot) ->
            val (total, _, _) = stickTriple
            val viewportHeight = jumpSnapshot.viewportHeightPx
            val viewportGrew = isViewportGrow(prevViewportHeight, viewportHeight)
            // Previous-emission semantics (not running max): a sticky
            // peak would report shrink on every emission while the
            // floating todo bar stays visible and disable idle unpins.
            prevViewportHeight = viewportHeight
            // Rows below the fold are indices < bottomVisibleIndex.
            unseenBelowCount = jumpSnapshot.bottomVisibleIndex.coerceAtLeast(0)
            // Single follow state: a drag or explicit user scroll clears
            // it; settling at the newest end (or within the enter
            // threshold) restores it.
            // While following, a data-revision change snaps to
            // index 0 with no animation (the revision effect
            // above); growth of the existing index-0 row never
            // scrolls here: reverseLayout anchors the viewport
            // bottom during layout and pushes older rows up,
            // which is the smooth streaming behaviour. The former
            // append-shift compensation is gone: LazyList anchors
            // the viewport by the first visible item's key, so
            // prepending rows keeps the anchor with no scroll at
            // all; the compensation was a redundant approximate
            // scrollBy (priced at average row height instead of
            // the inserted rows' height), not a sign fix.
            follow = nextFollow(
                prev = follow,
                distancePx = jumpSnapshot.distanceFromBottomPx,
                atContentEnd = jumpSnapshot.atContentEnd,
                hasItems = total > 0,
                isScrollInProgress = jumpSnapshot.isScrollInProgress,
                stickEnterPx = stickEnterPx,
                programmaticScroll = jumpSnapshot.isProgrammaticScroll,
                viewportGrew = viewportGrew,
                isDragged = jumpSnapshot.isDragged,
            )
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
    // Session switch: listState persists (unkeyed) while follow
    // resets per session — without this the reversed list would reopen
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
            // No fold scroll-compensation host: flat rows anchor
            // by key, and header/tool toggles re-anchor the tapped
            // item via requestScrollToItem (item branches below).
            // The card-local fold local stays unset (null-safe).
            CompositionLocalProvider(
                LocalWorkspaceRoot provides state.sessionInfo.workspace,
                LocalTickerMs provides viewModel.tickerMs,
            ) {
            LazyColumn(
                state = listState,
                // Bottom-anchored feed: index 0 (newest row, passed
                // reversed below) sits at the viewport bottom; growth
                // and appends push older rows up during layout, which
                // is what makes streaming smooth (no follow scrolls).
                reverseLayout = true,
                modifier = Modifier.fillMaxSize(),
                // Keep the bottom inset independent of the overlay pill
                // state: toggling contentPadding when the pill appears
                // changes viewport/content height, which flips the
                // distance predicate and loops (visible as a ~56dp
                // two-position scroll oscillation). The pill stays an
                // overlay in the Box above and never resizes the list.
                contentPadding = PaddingValues(
                    start = LocalAragentSpacingTokens.current.sm,
                    end = LocalAragentSpacingTokens.current.sm,
                    top = LocalAragentSpacingTokens.current.sm,
                    // Stable fixed bottom inset accounting for the
                    // jump FAB footprint (its 24dp bottom inset plus
                    // the 48dp touch-target height): the last
                    // response line clears both the composer boundary
                    // and the pill whenever it appears. Never tied to
                    // the jump-pill state (that oscillated).
                    bottom = LocalAragentSpacingTokens.current.xl +
                        LocalAragentDimensTokens.current.touchTarget,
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
                itemsIndexed(
                    visibleRows.asReversed(),
                    key = { _, row -> row.key },
                    contentType = { _, row ->
                        when (row) {
                            is TimelineRow.Entry -> "entry"
                            is TimelineRow.TurnDigestHeader -> "digest-header"
                            is TimelineRow.DigestTool -> "digest-tool"
                            is TimelineRow.TurnFooter -> "footer"
                        }
                    },
                ) { index, row ->
                    when (row) {
                        is TimelineRow.Entry -> when (val entry = row.entry) {
                            is ChatTimelineItem.Message -> TimelineMessage(
                                message = entry.message,
                                menuActions = menuActions,
                                showTurnMeta = row.isLastAssistantText,
                                modelName = entry.message.model,
                                thinkingParts = row.thinkingParts,
                            )
                            is ChatTimelineItem.Tool -> StandaloneToolCard(
                                tool = entry.tool,
                                forcedExpandedToolIds = openToolIds,
                                onExpansionChange = { toolId, open ->
                                    val wasOpen = toolId in openToolIds
                                    val toolInfo = listState.layoutInfo.visibleItemsInfo
                                        .firstOrNull { it.key == row.key }
                                    val firstVisible = listState.layoutInfo.visibleItemsInfo.firstOrNull()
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
                                    if (wasOpen != open && toolInfo != null && firstVisible != null) {
                                        listState.requestScrollToItem(
                                            toolInfo.index,
                                            anchorScrollOffsetPx(
                                                listState.firstVisibleItemScrollOffset,
                                                firstVisible.offset,
                                                toolInfo.offset,
                                            ),
                                        )
                                    }
                                },
                            )
                            is ChatTimelineItem.BashResult -> Unit
                        }
                        is TimelineRow.TurnDigestHeader -> TurnDigestHeaderRow(
                            tools = row.tools,
                            expanded = row.turnKey in expandedDigestKeys,
                            onToggle = {
                                // Anchor before the flip: capture the
                                // header's visual position, flip the
                                // hoisted set, then re-anchor to the
                                // header's post-toggle index in the
                                // same frame (requestScrollToItem
                                // overrides key-anchoring for exactly
                                // the next remeasure). Off-screen
                                // headers anchor the first visible
                                // item at its shifted index instead.
                                val info = listState.layoutInfo
                                val headerInfo = info.visibleItemsInfo.firstOrNull { it.key == row.key }
                                val firstVisible = info.visibleItemsInfo.firstOrNull()
                                val expanding = row.turnKey !in expandedDigestKeys
                                expandedDigestKeys = if (expanding) {
                                    expandedDigestKeys + row.turnKey
                                } else {
                                    expandedDigestKeys - row.turnKey
                                }
                                if (headerInfo != null && firstVisible != null) {
                                    listState.requestScrollToItem(
                                        indexAfterDigestToggle(headerInfo.index, expanding, row.tools.size),
                                        anchorScrollOffsetPx(
                                            listState.firstVisibleItemScrollOffset,
                                            firstVisible.offset,
                                            headerInfo.offset,
                                        ),
                                    )
                                } else if (firstVisible != null) {
                                    val shifted = if (firstVisible.index > index) {
                                        indexAfterDigestToggle(firstVisible.index, expanding, row.tools.size)
                                    } else {
                                        firstVisible.index
                                    }
                                    listState.requestScrollToItem(
                                        shifted,
                                        listState.firstVisibleItemScrollOffset,
                                    )
                                }
                            },
                        )
                        is TimelineRow.DigestTool -> DigestToolRow(
                            tool = row.tool,
                            forcedExpandedToolIds = openToolIds,
                            groupRunning = digestHeadByKey[row.turnKey]?.tools?.any { it.running }
                                ?: row.tool.running,
                            isLastInGroup = digestHeadByKey[row.turnKey]?.tools?.lastOrNull()?.id == row.tool.id,
                            onExpansionChange = { toolId, open ->
                                // Mount reports (wasOpen == open) only
                                // sync the set; a real toggle captures
                                // the tool's position and re-anchors
                                // it in the same frame.
                                val wasOpen = toolId in openToolIds
                                val toolInfo = listState.layoutInfo.visibleItemsInfo
                                    .firstOrNull { it.key == row.key }
                                val firstVisible = listState.layoutInfo.visibleItemsInfo.firstOrNull()
                                openToolIds = if (open) openToolIds + toolId else openToolIds - toolId
                                if (open && row.turnKey !in expandedDigestKeys) {
                                    expandedDigestKeys = expandedDigestKeys + row.turnKey
                                }
                                if (wasOpen != open && toolInfo != null && firstVisible != null) {
                                    listState.requestScrollToItem(
                                        toolInfo.index,
                                        anchorScrollOffsetPx(
                                            listState.firstVisibleItemScrollOffset,
                                            firstVisible.offset,
                                            toolInfo.offset,
                                        ),
                                    )
                                }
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
                            programmaticScrollGuard.withProgrammaticScroll {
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
                        .align(Alignment.BottomEnd)
                        .padding(end = LocalAragentSpacingTokens.current.sm, bottom = LocalAragentSpacingTokens.current.xl),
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
            // Active ask presents as a modal sheet; the folded row is its
            // only inline face (approval-focused, sheet-dismissed, or while
            // the sessions sheet is up — never two modal sheets, never both
            // faces at once).
            val askSheetVisible = (approval == null || !approvalFocused) &&
                !askSheetCollapsed &&
                !otherSheetOpen &&
                state.destination != AppDestination.Sessions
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
        // Bottom streaming dock: directly above the composer,
        // below every feed element (approval/ask and queued
        // chips included), so the streaming tail stays visible
        // even while scrolled up reading history (no follow
        // gate; the dock itself no-ops on a blank tail). The feed
        // is weight(1f), so dock growth (capped 320dp) shrinks
        // the viewport smoothly instead of reflowing feed rows.
        if (state.running) {
            StreamingDock(
                streamingText = streamingMessage?.message?.text.orEmpty(),
            )
        }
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
                follow = true
                val sendBaseline = visibleRows.size
                val animateOnSend = !state.running
                // Arm the programmatic guard synchronously, before the
                // optimistic row lands: collector emissions between the
                // append and the animation start must not read the
                // growth as follow-eligible and instant-jump under the
                // tween (RevScrollVmA pass-2 race).
                if (animateOnSend) programmaticScrollGuard.begin()
                viewModel.sendMessage()
                if (animateOnSend) {
                    attachScope.launch {
                        try {
                            withTimeoutOrNull(2_000L) {
                                snapshotFlow { listState.layoutInfo.totalItemsCount }
                                    .first { it > sendBaseline }
                            } ?: return@launch
                            programmaticScrollGuard.withProgrammaticScroll {
                                // One smooth action to the newest end.
                                // The former estimate-based animateScrollBy
                                // plus a clamped scrollBy snap stacked two
                                // scrolls (the send bounce); animate to item
                                // 0 directly instead — no estimate, no snap.
                                listState.animateScrollToItem(0)
                            }
                        } finally {
                            programmaticScrollGuard.end()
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
 * Bottom streaming dock (directly above the composer, below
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
                fontWeight = normalizedFontWeight(FontWeight.SemiBold, systemFontWeightAdjustment()),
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
    val doneCount = items.count { it.status == "completed" || it.status == "abandoned" || it.status == "skipped" }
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
                            "completed", "abandoned", "skipped" -> MaterialTheme.colorScheme.onSurfaceVariant
                            else -> MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = AragentAlpha.alpha60)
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


/** Last [maxLines] logical lines of [text], joined with `\n` (dock tail).
 *  Scans backward from the end and stops after [maxLines] line
 *  breaks, so a delta on a long reply touches only the tail
 *  instead of splitting the whole growing text every time. Line
 *  semantics mirror `String.lines()` + join: `\n`, `\r\n`, and
 *  lone `\r` all break lines, and one trailing terminator is
 *  dropped (it produced the trailing empty line `lines()` drops). */
internal fun streamingTailLines(text: String, maxLines: Int = 12): String {
    if (text.isEmpty() || maxLines <= 0) return ""
    var end = text.length
    when (text[end - 1]) {
        '\n' -> {
            end--
            if (end > 0 && text[end - 1] == '\r') end--
        }
        '\r' -> end--
    }
    var start = 0
    var breaks = 0
    var sawCr = false
    var foundStart = false
    var index = end - 1
    while (index >= 0 && !foundStart) {
        when (text[index]) {
            '\n' -> {
                breaks++
                if (breaks == maxLines) {
                    start = index + 1
                    foundStart = true
                } else if (index > 0 && text[index - 1] == '\r') {
                    // CR of a CRLF inside the tail: normalize below,
                    // and skip it so it is not counted as a lone break.
                    sawCr = true
                    index--
                }
            }
            '\r' -> {
                breaks++
                if (breaks == maxLines) {
                    start = index + 1
                    foundStart = true
                } else {
                    sawCr = true
                }
            }
            else -> Unit
        }
        index--
    }
    if (!sawCr) return text.substring(start, end)
    // Normalize CRLF/lone CR to '\n' within the tail only.
    val builder = StringBuilder(end - start)
    var i = start
    while (i < end) {
        when (val c = text[i]) {
            '\r' -> {
                builder.append('\n')
                if (i + 1 < end && text[i + 1] == '\n') i++
            }
            else -> builder.append(c)
        }
        i++
    }
    return builder.toString()
}


/** True when a working->idle transition after a long turn (>=30s) should
 *  play the completion haptic. */
internal fun shouldPlayCompletionHaptic(workingStartedAtMs: Long?, nowMs: Long): Boolean {
    val startedAtMs = workingStartedAtMs ?: return false
    return nowMs - startedAtMs >= 30_000L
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
