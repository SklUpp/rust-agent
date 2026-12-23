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
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.window.Popup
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
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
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
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.style.TextDecoration
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.JsonPrimitive
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.aragent.core.chatui.AssistantMessageCard
import dev.aragent.core.chatui.ChatActivity
import dev.aragent.core.chatui.ChatComposerCore
import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatModelOption
import dev.aragent.core.chatui.ChatStatusBar
import dev.aragent.core.chatui.ChatStatusKind
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ToolRun
import dev.aragent.core.chatui.ChatTurnFooter
import dev.aragent.core.chatui.LocalWorkspaceRoot
import dev.aragent.core.chatui.ChatTurnOutcome
import dev.aragent.core.chatui.ChatTurnSummary
import dev.aragent.core.chatui.MessageMenuActions
import dev.aragent.core.chatui.ModelPickerSheet
import dev.aragent.core.chatui.ToolExecutionCard
import dev.aragent.core.chatui.GroupedToolExecutionCard
import dev.aragent.core.chatui.UserMessageBubble
import dev.aragent.core.chatui.R as SharedR
import dev.aragent.core.routerui.RouterScreen
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentSpacingTokens
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.ErrorStateCard
import dev.aragent.core.ui.StatusTone
import dev.aragent.core.ui.formatCost
import kotlinx.coroutines.launch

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
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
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
        clipboard,
        copiedMessage,
        quotedMessage,
        forkFailed,
        rewindFailed,
    ) {
        MessageMenuActions(
            onCopy = { message ->
                clipboard.setText(AnnotatedString(message.text))
                scope.launch {
                    snackbarHostState.showSnackbar(copiedMessage)
                }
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
        AlertDialog(
            onDismissRequest = { rewindTarget = null },
            title = { Text(stringResource(R.string.message_rewind_title)) },
            text = {
                Text(
                    text = stringResource(R.string.message_rewind_message),
                    style = MaterialTheme.typography.bodyMedium,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        rewindTarget = null
                        viewModel.rewindFromMessage(target, onFailure = {
                            scope.launch {
                                snackbarHostState.showSnackbar(rewindFailed)
                            }
                        })
                    },
                    modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                ) {
                    Text(
                        text = stringResource(R.string.message_rewind_confirm),
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            },
            dismissButton = {
                TextButton(
                    onClick = { rewindTarget = null },
                    modifier = Modifier.heightIn(min = LocalAragentDimensTokens.current.touchTarget),
                ) {
                    Text(stringResource(R.string.cancel))
                }
            },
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
    val statusKind = when {
        state.approval != null -> ChatStatusKind.Paused
        state.ask != null -> ChatStatusKind.Paused
        state.running || state.connecting -> ChatStatusKind.Working
        else -> ChatStatusKind.Ready
    }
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
                    RouterScreen(
                        state = state.router,
                        managementKey = remember(state.providerOpen) {
                            viewModel.providerManagementSecret()
                        },
                        onStart = viewModel::startRouter,
                        onStop = viewModel::stopRouter,
                        onRefresh = viewModel::refreshRouterStatus,
                        onDismissError = viewModel::dismissRouterError,
                        modifier = Modifier.weight(1f).fillMaxWidth(),
                    )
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
                            val activity = currentChatActivity(state)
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
                                activityLabel = activity?.label,
                                activityDetail = activity?.detail,
                                onModelClick = if (state.connected && !state.connecting) {
                                    { modelPickerOpen = true }
                                } else {
                                    null
                                },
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
        state.running && state.cancelling -> stringResource(R.string.status_cancelling)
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
    val turnRows = remember(state.timeline, state.running, state.turnSummaries) {
        buildTimelineRows(state.timeline, state.running, state.turnSummaries)
    }
    val lastRowKey = turnRows.lastOrNull()?.key
    val density = LocalDensity.current
    val stickEnterPx = remember(density) { with(density) { 160.dp.roundToPx() } }
    val stickExitPx = remember(density) { with(density) { 320.dp.roundToPx() } }
    var stickToBottom by rememberSaveable(state.sessionId) { mutableStateOf(true) }
    LaunchedEffect(listState) {
        snapshotFlow {
            val info = listState.layoutInfo
            val lastVisible = info.visibleItemsInfo.lastOrNull()
            val distance = if (lastVisible == null) {
                Int.MAX_VALUE
            } else {
                (lastVisible.offset + lastVisible.size) - info.viewportEndOffset
            }
            Triple(info.totalItemsCount, lastVisible?.index == info.totalItemsCount - 1, distance)
        }.collect { (total, isLastVisible, distance) ->
            val nearBottom = total > 0 && isLastVisible && distance <= stickEnterPx
            val atContentEnd = total > 0 && !listState.canScrollForward
            if (nearBottom || atContentEnd) {
                stickToBottom = true
            } else if (total > 0 && listState.isScrollInProgress) {
                stickToBottom = false
            } else if (total > 0 && isLastVisible && distance > stickExitPx) {
                stickToBottom = false
            }
        }
    }
    LaunchedEffect(state.sessionId, turnRows.size, lastRowKey) {
        if (stickToBottom && turnRows.isNotEmpty()) {
            listState.animateScrollToItem(turnRows.lastIndex, Int.MAX_VALUE)
        }
    }
    LaunchedEffect(listState) {
        snapshotFlow {
            val info = listState.layoutInfo
            info.visibleItemsInfo
                .lastOrNull { it.index == info.totalItemsCount - 1 }
                ?.let { it.offset + it.size }
        }.collect { end ->
            val total = listState.layoutInfo.totalItemsCount
            if (stickToBottom && end != null && total > 0 && !listState.isScrollInProgress) {
                listState.scrollToItem(total - 1, Int.MAX_VALUE)
            }
        }
    }
    var showJumpToLatest by remember(state.sessionId) { mutableStateOf(false) }
    LaunchedEffect(listState) {
        snapshotFlow {
            val info = listState.layoutInfo
            val lastVisible = info.visibleItemsInfo.lastOrNull { it.index == info.totalItemsCount - 1 }
            val isLastVisible = lastVisible != null && info.totalItemsCount > 0
            val distancePx = if (lastVisible == null) {
                Int.MAX_VALUE
            } else {
                (lastVisible.offset + lastVisible.size) - info.viewportEndOffset
            }
            Triple(isLastVisible, distancePx, info.viewportEndOffset - info.viewportStartOffset)
        }.collect { (isLastVisible, distancePx, viewportPx) ->
            showJumpToLatest = shouldShowJumpToLatest(
                isLastItemVisible = isLastVisible,
                distanceFromBottomPx = distancePx,
                viewportHeightPx = viewportPx,
                totalItemsCount = listState.layoutInfo.totalItemsCount,
            )
        }
    }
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
            SessionStatsFloatingButton(state = state, modifier = Modifier.weight(1f))
        }
        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            CompositionLocalProvider(LocalWorkspaceRoot provides state.sessionInfo.workspace) {
            LazyColumn(
                state = listState,
                modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(
                    start = LocalAragentSpacingTokens.current.sm,
                    end = LocalAragentSpacingTokens.current.sm,
                    top = LocalAragentSpacingTokens.current.sm,
                    bottom = LocalAragentSpacingTokens.current.sm,
                ),
                verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.xs),
            ) {
                if (turnRows.isEmpty()) {
                    item(key = "empty-state") {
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
                        }
                    }
                }
                items(turnRows, key = { it.key }) { row ->
                    when (row) {
                        is TimelineRow.Entry -> when (val entry = row.entry) {
                            is ChatTimelineItem.Message -> TimelineMessage(
                                message = entry.message,
                                menuActions = menuActions,
                                showTurnMeta = row.isLastAssistantText,
                                modelName = entry.message.model,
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
                            durationMs = row.summary.requestDurationMs
                                ?: (row.summary.startedAt?.let { start ->
                                    row.summary.finishedAt?.let { finish -> finish - start }
                                }),
                            toolCardsContent = { categoryTools ->
                                categoryTools.forEach { tool ->
                                    ToolExecutionCard(
                                        tool = tool,
                                        showTimestamp = false,
                                        onStopTurn = { viewModel.cancelTurn() },
                                    )
                                }
                            },
                        )
                        is TimelineRow.TurnFooter -> ChatTurnFooter(summary = row.summary)
                        is TimelineRow.ToolGroup -> GroupedToolExecutionCard(
                            tools = row.tools.map { it.tool },
                            onStopTurn = { viewModel.cancelTurn() },
                        )
                    }
                }
                if (state.running) {
                    item(key = "live-status") {
                        val runningToolName = remember(state.timeline) {
                            state.timeline.filterIsInstance<ChatTimelineItem.Tool>()
                                .lastOrNull { it.tool.running }?.tool?.name
                        }
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(vertical = LocalAragentSpacingTokens.current.xs),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
                        ) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(LocalAragentDimensTokens.current.iconMd),
                                strokeWidth = 2.dp,
                                color = MaterialTheme.colorScheme.primary,
                            )
                            Text(
                                text = runningToolName?.let { stringResource(R.string.live_status_running, it) }
                                    ?: stringResource(R.string.live_status_thinking),
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
            }
            val todoItems = remember(state.timeline) { latestTodoItems(state.timeline) }
            if (todoItems.any { it.status == "in_progress" || it.status == "pending" || it.status == "blocked" }) {
                TodoFloatingBar(
                    items = todoItems,
                    modifier = Modifier
                        .align(Alignment.TopStart)
                        .padding(start = LocalAragentSpacingTokens.current.sm, top = LocalAragentSpacingTokens.current.sm, end = LocalAragentSpacingTokens.current.sm),
                )
            }
            if (showJumpToLatest && turnRows.isNotEmpty()) {
                val unseenBelow = (turnRows.lastIndex -
                    (listState.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: turnRows.lastIndex))
                    .coerceAtLeast(0)
                SmallFloatingActionButton(
                    onClick = {
                        stickToBottom = true
                        showJumpToLatest = false
                        attachScope.launch {
                            listState.animateScrollToItem(turnRows.lastIndex, Int.MAX_VALUE)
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
        val contextPercent = state.contextPercent
        if (contextPercent != null && contextPercent >= 90) {
            Surface(
                color = MaterialTheme.colorScheme.tertiaryContainer,
                contentColor = MaterialTheme.colorScheme.onTertiaryContainer,
                shape = MaterialTheme.shapes.small,
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(
                        horizontal = LocalAragentSpacingTokens.current.sm,
                        vertical = LocalAragentSpacingTokens.current.xs,
                    ),
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.dense),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.Warning,
                        contentDescription = null,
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
                color = MaterialTheme.colorScheme.errorContainer,
                contentColor = MaterialTheme.colorScheme.onErrorContainer,
                shape = MaterialTheme.shapes.small,
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(
                        horizontal = LocalAragentSpacingTokens.current.sm,
                        vertical = LocalAragentSpacingTokens.current.xs,
                    ),
            ) {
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
        val approval = state.approval
        if (approval != null) {
            ApprovalCard(
                approval = approval,
                error = state.error,
                submitting = state.approvalSubmitting,
                onRespond = viewModel::respondApproval,
            )
        }
        val ask = state.ask
        if (ask != null) {
            AskCard(
                ask = ask,
                error = state.error,
                submitting = state.askSubmitting,
                onRespond = viewModel::respondAsk,
            )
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
            onSend = viewModel::sendMessage,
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
                        .size(20.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = stringResource(R.string.attachment_remove_description),
                        modifier = Modifier.size(LocalAragentDimensTokens.current.iconSm),
                    )
                }
            }
        }
    }
}

/** Compact chip for one not-yet-journaled queued prompt (steer sent
 * while a turn runs): text plus a remove X that drops it via
 * `queue.drop` and restores its text to the draft. */
@Composable
private fun QueuedPromptChip(text: String, onRemove: () -> Unit) {
    Surface(
        shape = RoundedCornerShape(16.dp),
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.padding(start = LocalAragentSpacingTokens.current.md, end = LocalAragentSpacingTokens.current.xs),
        ) {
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
private fun currentChatActivity(state: AgentChatUiState): ChatActivity? {
    if (!state.running && !state.cancelling) return null
    if (state.cancelling) {
        return ChatActivity(
            label = stringResource(R.string.status_cancelling),
            active = true,
            tone = StatusTone.Warning,
        )
    }
    val runningTool = state.timeline
        .lastOrNull { it is ChatTimelineItem.Tool && it.tool.running } as? ChatTimelineItem.Tool
    if (runningTool != null) {
        val tool = runningTool.tool
        val toolName = tool.name.replaceFirstChar { it.uppercase() }
        return ChatActivity(
            label = stringResource(SharedR.string.activity_tool, toolName),
            detail = tool.argsSummary.takeIf { it.isNotBlank() },
            active = true,
            tone = StatusTone.Info,
        )
    }
    val streaming = state.timeline
        .lastOrNull { it is ChatTimelineItem.Message && it.message.streaming } as? ChatTimelineItem.Message
    val message = streaming?.message
    return when {
        message != null && message.text.isNotEmpty() -> ChatActivity(
            label = stringResource(SharedR.string.activity_responding),
            active = true,
            tone = StatusTone.Info,
        )
        else -> ChatActivity(
            label = stringResource(SharedR.string.activity_thinking),
            active = true,
            tone = StatusTone.Info,
        )
    }
}

@Composable
private fun TimelineMessage(
    message: ChatMessage,
    menuActions: MessageMenuActions,
    showTurnMeta: Boolean = false,
    modelName: String? = null,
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
        )
        "status", "cancel", "compaction" -> TimelineNotice(message)
        else -> AssistantMessageCard(
            message = message,
            menuActions = menuActions,
            showTurnMeta = showTurnMeta,
            modelName = modelName,
        )
    }
}

@Composable
private fun TimelineNotice(message: ChatMessage) {
    val cancelled = message.role == "cancel"
    val compaction = message.role == "compaction"
    val neutral = cancelled || compaction
    val label = stringResource(
        when {
            cancelled -> R.string.timeline_cancelled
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
    val containerColor = if (neutral) {
        MaterialTheme.colorScheme.surfaceContainerHigh
    } else {
        MaterialTheme.colorScheme.errorContainer
    }
    val contentColor = if (neutral) {
        MaterialTheme.colorScheme.onSurfaceVariant
    } else {
        MaterialTheme.colorScheme.onErrorContainer
    }
    Surface(
        color = containerColor,
        contentColor = contentColor,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .semantics { contentDescription = noticeDescription },
    ) {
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
                modifier = Modifier.size(LocalAragentSpacingTokens.current.lg),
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

internal sealed interface TimelineRow {
    val key: String

    data class Entry(
        val entry: ChatTimelineItem,
        val isLastAssistantText: Boolean = false,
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

    /** Completed-turn digest placed before the final assistant text;
     *  its expanded categories render the turn's tool cards. */
    data class TurnDigest(
        val turnKey: String,
        val summary: ChatTurnSummary,
        val tools: List<ToolRun>,
    ) : TimelineRow {
        override val key: String get() = "turn-digest-$turnKey"
    }

    /** Consecutive same-name tool calls merged into one `Name (N)` row. */
    data class ToolGroup(val tools: List<ChatTimelineItem.Tool>) : TimelineRow {
        override val key: String get() = "toolgroup-${tools.first().key}"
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


private fun formatSessionBytes(bytes: Long): String {
    var value = bytes.coerceAtLeast(0).toDouble()
    var unit = "B"
    for (next in listOf("KB", "MB", "GB")) {
        if (value < 1024.0) break
        value /= 1024.0
        unit = next
    }
    return if (unit == "B") {
        "${bytes.coerceAtLeast(0)} B"
    } else {
        String.format(Locale.US, "%.1f %s", value, unit)
    }
}

@Composable
private fun SessionStatRow(label: String, value: String) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.sm),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            modifier = Modifier.weight(1f),
        )
        Text(
            text = value,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurface,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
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
            color = MaterialTheme.colorScheme.errorContainer,
            shape = MaterialTheme.shapes.small,
            modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.sm, vertical = LocalAragentSpacingTokens.current.xs).fillMaxWidth(),
        ) {
            Text(
                text = stringResource(R.string.chat_corrupt_readonly),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onErrorContainer,
                modifier = Modifier.padding(horizontal = LocalAragentSpacingTokens.current.md, vertical = LocalAragentSpacingTokens.current.sm),
            )
        }
    }
}

@Composable
private fun SessionStatsFloatingButton(state: AgentChatUiState, modifier: Modifier = Modifier) {
    var open by remember(state.sessionId) { mutableStateOf(false) }
    val session = state.sessions.firstOrNull { it.id == state.sessionId }
    val backendStats = state.sessionStats
    val assistantMessages = state.timeline.filterIsInstance<ChatTimelineItem.Message>()
        .filter { it.message.role == "assistant" }
    val messageCount = backendStats?.let { (it.userMessages + it.assistantMessages).toInt() }
        ?: state.timeline.count { it is ChatTimelineItem.Message }
    val turnCount = backendStats?.turns?.toInt()
        ?: state.timeline.count { it is ChatTimelineItem.Message && it.message.role == "user" }
    val tokensIn = backendStats?.tokensIn
        ?: assistantMessages.sumOf { it.message.tokensIn ?: 0L }
    val tokensOut = backendStats?.tokensOut
        ?: assistantMessages.sumOf { it.message.tokensOut ?: 0L }
    val updatedLabel = session?.lastActivityAt?.let { at ->
        SimpleDateFormat("dd.MM HH:mm", Locale.getDefault()).format(Date(at))
    } ?: "—"
    Box(modifier = modifier.fillMaxWidth()) {
        SmallFloatingActionButton(
            onClick = { open = !open },
            modifier = Modifier.align(Alignment.TopEnd),
            containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
            contentColor = MaterialTheme.colorScheme.onSurface,
        ) {
            Icon(
                imageVector = Icons.Outlined.Info,
                contentDescription = stringResource(R.string.chat_stats_button),
            )
        }
        if (open) {
            Popup(
                alignment = Alignment.TopEnd,
                onDismissRequest = { open = false },
            ) {
                Surface(
                    color = MaterialTheme.colorScheme.surfaceContainerHigh,
                    shape = MaterialTheme.shapes.small,
                    modifier = Modifier
                        .padding(top = LocalAragentDimensTokens.current.touchTarget)
                        .width(264.dp),
            ) {
                Column(
                    modifier = Modifier.padding(10.dp),
                    verticalArrangement = Arrangement.spacedBy(LocalAragentSpacingTokens.current.dense),
                ) {
                    SessionStatRow(
                        label = stringResource(R.string.chat_stats_session),
                        value = session?.title?.takeIf { it.isNotBlank() }
                            ?: state.sessionId?.take(8)
                            ?: "—",
                    )
                    SessionStatRow(
                        label = stringResource(R.string.chat_stats_model),
                        value = session?.model?.takeIf { it.isNotBlank() }
                            ?: state.model.takeIf { it.isNotBlank() }
                            ?: "—",
                    )
                    val workspace = session?.workspace.orEmpty()
                    if (workspace.isNotBlank()) {
                        SessionStatRow(
                            label = stringResource(R.string.chat_stats_workspace),
                            value = workspace,
                        )
                    }
                    SessionStatRow(
                        label = stringResource(R.string.chat_stats_messages),
                        value = messageCount.toString(),
                    )
                    SessionStatRow(
                        label = stringResource(R.string.chat_stats_turns),
                        value = turnCount.toString(),
                    )
                    SessionStatRow(
                        label = stringResource(R.string.chat_stats_tokens_in),
                        value = tokensIn.toString(),
                    )
                    SessionStatRow(
                        label = stringResource(R.string.chat_stats_tokens_out),
                        value = tokensOut.toString(),
                    )
                    backendStats?.let { stats ->
                        SessionStatRow(
                            label = stringResource(R.string.chat_stats_tool_calls),
                            value = stats.toolCalls.toString(),
                        )
                        stats.reasoningTokens?.let { reasoning ->
                            SessionStatRow(
                                label = stringResource(R.string.chat_stats_reasoning),
                                value = reasoning.toString(),
                            )
                        }
                        stats.totalTokens?.let { total ->
                            SessionStatRow(
                                label = stringResource(R.string.chat_stats_total_tokens),
                                value = total.toString(),
                            )
                        }
                        stats.cacheReadTokens?.let { cacheRead ->
                            SessionStatRow(
                                label = stringResource(R.string.chat_stats_cache_read),
                                value = cacheRead.toString(),
                            )
                        }
                        stats.cacheWriteTokens?.let { cacheWrite ->
                            SessionStatRow(
                                label = stringResource(R.string.chat_stats_cache_write),
                                value = cacheWrite.toString(),
                            )
                        }
                        stats.cost?.takeIf { it > 0.0 }?.let { billed ->
                            SessionStatRow(
                                label = stringResource(R.string.chat_stats_cost),
                                value = formatCost(billed),
                            )
                        }
                        stats.premiumRequests?.takeIf { it > 0L }?.let { premium ->
                            SessionStatRow(
                                label = stringResource(R.string.chat_stats_premium),
                                value = premium.toString(),
                            )
                        }
                    }
                    session?.fileSizeBytes?.let { size ->
                        SessionStatRow(
                            label = stringResource(R.string.chat_stats_size),
                            value = formatSessionBytes(size),
                        )
                    }
                    SessionStatRow(
                        label = stringResource(R.string.chat_stats_updated),
                        value = updatedLabel,
                    )
                }
            }
            }
        }
    }
}

@Composable
private fun TodoFloatingBar(items: List<TodoUiItem>, modifier: Modifier = Modifier) {
    // Compact only: the source todo card in the timeline owns the full
    // per-phase list (items are derived from that card, see
    // latestTodoItems), so an expandable duplicate list here is dropped.
    val current = items.firstOrNull { it.status == "in_progress" }
        ?: items.firstOrNull { it.status == "blocked" }
        ?: items.firstOrNull { it.status == "pending" }
    val doneCount = items.count { it.status == "completed" || it.status == "abandoned" }
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        shape = MaterialTheme.shapes.small,
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = LocalAragentSpacingTokens.current.sm),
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
    }
}

/** Jump-to-latest pill visibility: shown when the last item is not
 *  visible (and the list is non-empty) or the distance from the
 *  viewport end exceeds ~1 viewport. */
internal fun shouldShowJumpToLatest(
    isLastItemVisible: Boolean,
    distanceFromBottomPx: Int,
    viewportHeightPx: Int,
    totalItemsCount: Int,
): Boolean {
    if (viewportHeightPx <= 0 || totalItemsCount <= 0) return false
    return !isLastItemVisible || distanceFromBottomPx.coerceAtLeast(0) > viewportHeightPx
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
        val lastAssistantTextIndex = if (active) {
            -1
        } else {
            turn.indices.lastOrNull { turnIndex ->
                val candidate = turn[turnIndex] as? ChatTimelineItem.Message ?: return@lastOrNull false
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
        // Completed turns: tool cards move inside the digest row above
        // the final answer instead of duplicating as loose feed cards.
        // Running turns keep live cards; non-completed outcomes keep
        // their cards + outcome footer visible.
        val hideToolCards = !active && segmentSummary != null &&
            segmentSummary.outcome == ChatTurnOutcome.Completed && segmentTools.isNotEmpty()
        var digestEmitted = false
        var i = 0
        while (i < turn.size) {
            val entry = turn[i]
            if (entry is ChatTimelineItem.Tool) {
                val contextRun = dev.aragent.core.chatui.isContextToolName(entry.tool.name)
                var j = i + 1
                while (j < turn.size) {
                    val next = turn[j] as? ChatTimelineItem.Tool ?: break
                    val continues = if (contextRun) {
                        dev.aragent.core.chatui.isContextToolName(next.tool.name)
                    } else {
                        next.tool.name.equals(entry.tool.name, ignoreCase = true)
                    }
                    if (!continues) break
                    j++
                }
                // Accepted morph: a lone expanded context tool collapses
                // when the 2nd run member lands (single-card saveable slot
                // differs from the group slot). Stable after grouping.
                if (hideToolCards) {
                    i = j
                } else if (j - i >= 2) {
                    rows += TimelineRow.ToolGroup(turn.subList(i, j).filterIsInstance<ChatTimelineItem.Tool>())
                    i = j
                } else {
                    rows += TimelineRow.Entry(entry, isLastAssistantText = i == lastAssistantTextIndex)
                    i++
                }
            } else {
                if (hideToolCards && !digestEmitted && lastAssistantTextIndex >= 0 && i == lastAssistantTextIndex) {
                    rows += TimelineRow.TurnDigest(
                        turnKey = turn.last().key,
                        summary = segmentSummary!!,
                        tools = segmentTools,
                    )
                    digestEmitted = true
                }
                rows += TimelineRow.Entry(entry, isLastAssistantText = i == lastAssistantTextIndex)
                i++
            }
        }
        if (!active) {
            if (hideToolCards && !digestEmitted) {
                rows += TimelineRow.TurnDigest(
                    turnKey = turn.last().key,
                    summary = segmentSummary!!,
                    tools = segmentTools,
                )
            }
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
    var ttftMs: Long? = null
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
                        if (message.text.contains("interrupt", ignoreCase = true)) {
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
                        message.ttftMs?.let { if (ttftMs == null) ttftMs = it }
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
        ttftMs = backend?.ttftMs ?: ttftMs,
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

internal fun formatSessionTime(createdAt: Long?): String? {
    if (createdAt == null || createdAt <= 0L) return null
    return runCatching {
        java.text.SimpleDateFormat("yyyy-MM-dd HH:mm", java.util.Locale.getDefault())
            .format(java.util.Date(createdAt))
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

