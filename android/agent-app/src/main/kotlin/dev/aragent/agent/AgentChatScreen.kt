package dev.aragent.agent

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.aragent.core.chatui.AssistantMessageCard
import dev.aragent.core.chatui.ChatActivity
import dev.aragent.core.chatui.ChatActivityBar
import dev.aragent.core.chatui.ChatComposerCore
import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatModelOption
import dev.aragent.core.chatui.ChatStatusBar
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ChatTurnFooter
import dev.aragent.core.chatui.ChatTurnOutcome
import dev.aragent.core.chatui.ChatTurnSummary
import dev.aragent.core.chatui.MessageMenuActions
import dev.aragent.core.chatui.ModelPickerSheet
import dev.aragent.core.chatui.ToolExecutionCard
import dev.aragent.core.chatui.UserMessageBubble
import dev.aragent.core.chatui.R as SharedR
import dev.aragent.core.routerui.RouterScreen
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentSpacingTokens
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.ErrorStateCard
import dev.aragent.core.ui.StatusTone
import kotlinx.coroutines.launch

@Composable
fun AgentChatScreen(viewModel: AgentChatViewModel) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    var modelPickerOpen by rememberSaveable { mutableStateOf(false) }
    var menuOpen by rememberSaveable { mutableStateOf(false) }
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
    val forkUnavailable = stringResource(R.string.message_fork_unavailable)
    val rollbackUnavailable = stringResource(R.string.message_rollback_unavailable)
    val menuActions = remember(
        scope,
        clipboard,
        copiedMessage,
        quotedMessage,
        forkUnavailable,
        rollbackUnavailable,
    ) {
        MessageMenuActions(
            onCopy = { message ->
                clipboard.setText(AnnotatedString(message.text))
                scope.launch {
                    snackbarHostState.showSnackbar(copiedMessage)
                }
            },
            onFork = {
                scope.launch {
                    snackbarHostState.showSnackbar(forkUnavailable)
                }
            },
            onRollback = {
                scope.launch {
                    snackbarHostState.showSnackbar(rollbackUnavailable)
                }
            },
            onQuote = { message ->
                viewModel.quoteMessage(message)
                scope.launch {
                    snackbarHostState.showSnackbar(quotedMessage)
                }
            },
        )
    }
    val modelPillText = if (state.model.isBlank()) {
        stringResource(R.string.model_select_placeholder)
    } else {
        state.model
    }
    val contextLabel = sessionContextLabel(state)
    val statusLabel = agentStatusLabel(state)
    val tokenTotals = remember(state.timeline) { aggregateTimelineTokens(state.timeline) }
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
                            .heightIn(min = AragentDimensTokens.touchTarget)
                            .padding(horizontal = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        TextButton(
                            onClick = viewModel::closeProviders,
                            modifier = Modifier.heightIn(min = AragentDimensTokens.touchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                                contentDescription = null,
                                modifier = Modifier.size(18.dp),
                            )
                            Text(
                                text = stringResource(R.string.back),
                                modifier = Modifier.padding(start = AragentSpacingTokens.xs),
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
                                    .size(AragentSpacingTokens.xxl)
                                    .semantics { contentDescription = connectingDescription },
                            )
                            Text(
                                text = stringResource(R.string.connecting_text),
                                modifier = Modifier.padding(top = AragentSpacingTokens.md),
                            )
                        }
                    }
                    else -> ChatContent(
                        state = state,
                        viewModel = viewModel,
                        menuActions = menuActions,
                        statusBar = {
                            ChatStatusBar(
                                status = statusLabel,
                                active = state.running,
                                model = modelPillText,
                                session = contextLabel,
                                tokensIn = tokenTotals.tokensIn,
                                tokensOut = tokenTotals.tokensOut,
                                cacheRead = tokenTotals.cacheRead,
                                cacheWrite = tokenTotals.cacheWrite,
                                onModelClick = if (state.connected && !state.connecting) {
                                    { modelPickerOpen = true }
                                } else {
                                    null
                                },
                                modifier = Modifier.fillMaxWidth(),
                                trailing = {
                                    Box {
                                        IconButton(
                                            onClick = { menuOpen = true },
                                            modifier = Modifier.size(AragentDimensTokens.touchTarget),
                                        ) {
                                            Icon(
                                                imageVector = Icons.Outlined.MoreVert,
                                                contentDescription = stringResource(R.string.more_actions),
                                            )
                                        }
                                        DropdownMenu(
                                            expanded = menuOpen,
                                            onDismissRequest = { menuOpen = false },
                                        ) {
                                            AgentMenuItem(
                                                text = stringResource(R.string.menu_sessions),
                                                icon = AragentIcons.Outlined.History,
                                                onClick = {
                                                    menuOpen = false
                                                    viewModel.openSessions()
                                                },
                                                enabled = canMutateSession,
                                            )
                                            AgentMenuItem(
                                                text = stringResource(R.string.menu_new_session),
                                                icon = Icons.Outlined.Add,
                                                onClick = {
                                                    menuOpen = false
                                                    viewModel.newSession()
                                                },
                                                enabled = canMutateSession,
                                            )
                                            AgentMenuItem(
                                                text = stringResource(R.string.menu_session_info),
                                                icon = Icons.Outlined.Info,
                                                onClick = {
                                                    menuOpen = false
                                                    sessionInfoOpen = true
                                                },
                                            )
                                            AgentMenuItem(
                                                text = stringResource(R.string.providers_title),
                                                icon = AragentIcons.Outlined.Router,
                                                onClick = {
                                                    menuOpen = false
                                                    viewModel.openProviders()
                                                },
                                                enabled = canMutateSession,
                                            )
                                            AgentMenuItem(
                                                text = stringResource(R.string.menu_refresh_models),
                                                icon = Icons.Outlined.Refresh,
                                                onClick = {
                                                    menuOpen = false
                                                    viewModel.refreshModels()
                                                },
                                                enabled = state.connected &&
                                                    !state.connecting &&
                                                    !state.modelsLoading,
                                            )
                                            if (state.running) {
                                                AgentMenuItem(
                                                    text = stringResource(R.string.menu_cancel_turn),
                                                    icon = AragentIcons.Outlined.Stop,
                                                    onClick = {
                                                        menuOpen = false
                                                        viewModel.cancelTurn()
                                                    },
                                                    enabled = !state.cancelling,
                                                )
                                            }
                                        }
                                    }
                                },
                            )
                        },
                    )
                }
            }
        }
        if (state.sessionsOpen) {
            SessionsSheet(state = state, viewModel = viewModel)
        }
        if (sessionInfoOpen) {
            SessionInfoSheet(
                state = state,
                onDismiss = { sessionInfoOpen = false },
            )
        }
        if (modelPickerOpen) {
            ModelPickerSheet(
                models = state.models.map { ChatModelOption(provider = "", modelId = it) },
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

@Composable
private fun AgentMenuItem(
    text: String,
    icon: ImageVector,
    onClick: () -> Unit,
    enabled: Boolean = true,
) {
    DropdownMenuItem(
        text = { Text(text = text) },
        onClick = onClick,
        enabled = enabled,
        leadingIcon = {
            Icon(
                imageVector = icon,
                contentDescription = null,
                modifier = Modifier.size(20.dp),
            )
        },
        modifier = Modifier.heightIn(min = AragentDimensTokens.touchTarget),
    )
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
        else -> when (state.status.lowercase()) {
            "starting" -> stringResource(R.string.status_starting)
            "ready" -> stringResource(R.string.status_ready)
            "thinking" -> stringResource(R.string.status_thinking)
            "completed" -> stringResource(R.string.status_completed)
            "cancelled", "canceled" -> stringResource(R.string.status_cancelled)
            "stopped" -> stringResource(R.string.status_stopped)
            "failed", "error" -> stringResource(R.string.status_error)
            else -> {
                if (state.status.isBlank()) {
                    stringResource(R.string.status_ready)
                } else {
                    state.status
                }
            }
        }
    }
}

@Composable
private fun ChatContent(
    state: AgentChatUiState,
    viewModel: AgentChatViewModel,
    menuActions: MessageMenuActions,
    statusBar: @Composable () -> Unit,
) {
    val listState = rememberLazyListState()
    val turnRows = remember(state.timeline, state.running) {
        buildTimelineRows(state.timeline, state.running)
    }
    val lastRowKey = turnRows.lastOrNull()?.key
    LaunchedEffect(state.sessionId, turnRows.size, lastRowKey) {
        if (turnRows.isNotEmpty()) {
            listState.scrollToItem(turnRows.lastIndex)
        }
    }
    val emptyLabel = stringResource(R.string.chat_empty_state)
    val connectionLostTitle = stringResource(R.string.connection_lost_title)
    val serverUnreachable = stringResource(R.string.server_unreachable)
    val retryLabel = stringResource(R.string.retry)
    val progressDescription = stringResource(
        if (state.cancelling) R.string.cancelling_indicator else R.string.assistant_responding,
    )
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
                modifier = Modifier.padding(
                    horizontal = AragentSpacingTokens.md,
                    vertical = AragentSpacingTokens.xs,
                ),
            )
        } else if (error != null) {
            ErrorBannerCard(
                errorText = error,
                onDismiss = viewModel::dismissError,
                modifier = Modifier.padding(
                    horizontal = AragentSpacingTokens.md,
                    vertical = AragentSpacingTokens.xxs,
                ),
            )
        }
        if (state.running) {
            LinearProgressIndicator(
                modifier = Modifier
                    .fillMaxWidth()
                    .semantics { contentDescription = progressDescription },
            )
        }
        LazyColumn(
            state = listState,
            modifier = Modifier.weight(1f).fillMaxWidth(),
            contentPadding = PaddingValues(
                horizontal = 4.dp,
                vertical = 4.dp,
            ),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            if (turnRows.isEmpty()) {
                item(key = "empty-state") {
                    Text(
                        text = emptyLabel,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(
                            horizontal = AragentSpacingTokens.xs,
                            vertical = 4.dp,
                        ),
                    )
                }
            }
            items(turnRows, key = { it.key }) { row ->
                when (row) {
                    is TimelineRow.Entry -> when (val entry = row.entry) {
                        is ChatTimelineItem.Message -> TimelineMessage(
                            message = entry.message,
                            menuActions = menuActions,
                        )
                        is ChatTimelineItem.Tool -> ToolExecutionCard(
                            tool = entry.tool,
                            showTimestamp = false,
                        )
                        is ChatTimelineItem.BashResult -> Unit
                    }
                    is TimelineRow.TurnFooter -> ChatTurnFooter(summary = row.summary)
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
        } else {
            currentChatActivity(state)?.let { activity ->
                ChatActivityBar(
                    activity = activity,
                    modifier = Modifier.padding(horizontal = 4.dp, vertical = 2.dp),
                )
            }
        }
        ChatComposerCore(
            draft = state.input,
            streaming = state.running,
            enabled = state.connected && state.sessionId != null,
            sendEnabled = state.model.isNotBlank(),
            placeholder = placeholder,
            onDraftChange = viewModel::updateInput,
            onSend = viewModel::sendMessage,
            onAbort = viewModel::cancelTurn,
            aborting = state.cancelling,
            applyImePadding = false,
        )
        statusBar()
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
) {
    when (message.role) {
        "user" -> UserMessageBubble(
            message = message,
            menuActions = menuActions,
        )
        "assistant" -> AssistantMessageCard(
            message = message,
            menuActions = menuActions,
        )
        "status", "cancel" -> TimelineNotice(message)
        else -> AssistantMessageCard(
            message = message,
            menuActions = menuActions,
        )
    }
}

@Composable
private fun TimelineNotice(message: ChatMessage) {
    val cancelled = message.role == "cancel"
    val label = stringResource(
        if (cancelled) R.string.timeline_cancelled else R.string.timeline_status,
    )
    val noticeDescription = stringResource(
        R.string.timeline_notice_description,
        label,
        message.text,
    )
    val containerColor = if (cancelled) {
        MaterialTheme.colorScheme.surfaceContainerHigh
    } else {
        MaterialTheme.colorScheme.errorContainer
    }
    val contentColor = if (cancelled) {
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
                horizontal = AragentSpacingTokens.md,
                vertical = AragentSpacingTokens.sm,
            ),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
        ) {
            Icon(
                imageVector = if (cancelled) {
                    AragentIcons.Outlined.Stop
                } else {
                    AragentIcons.Outlined.ErrorOutline
                },
                contentDescription = null,
                modifier = Modifier.size(16.dp),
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

private sealed interface TimelineRow {
    val key: String

    data class Entry(val entry: ChatTimelineItem) : TimelineRow {
        override val key: String get() = entry.key
    }

    data class TurnFooter(
        val lastEntryKey: String,
        val summary: ChatTurnSummary,
    ) : TimelineRow {
        override val key: String get() = "turn-meta-$lastEntryKey"
    }
}

/**
 * Splits a flat timeline into turns beginning at each user message. A turn's
 * metadata footer is emitted after its last entry once the turn is inactive.
 * Leading non-user entries share a leading turn so replayed/legacy timelines
 * still show their metadata.
 */
private fun buildTimelineRows(
    timeline: List<ChatTimelineItem>,
    running: Boolean,
): List<TimelineRow> {
    if (timeline.isEmpty()) return emptyList()
    val turns = ArrayList<MutableList<ChatTimelineItem>>()
    var current = ArrayList<ChatTimelineItem>()
    for (entry in timeline) {
        val startsTurn = entry is ChatTimelineItem.Message && entry.message.role == "user"
        if (startsTurn && current.isNotEmpty()) {
            turns += current
            current = ArrayList()
        }
        current += entry
    }
    if (current.isNotEmpty()) turns += current
    val rows = ArrayList<TimelineRow>(timeline.size + turns.size)
    turns.forEachIndexed { index, turn ->
        for (entry in turn) rows += TimelineRow.Entry(entry)
        val active = running && index == turns.lastIndex
        if (!active) {
            summarizeTurn(turn)?.let { summary ->
                rows += TimelineRow.TurnFooter(turn.last().key, summary)
            }
        }
    }
    return rows
}

private fun summarizeTurn(entries: List<ChatTimelineItem>): ChatTurnSummary? {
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
                    }
                }
            }
            is ChatTimelineItem.Tool -> record(entry.tool.createdAt)
            is ChatTimelineItem.BashResult -> Unit
        }
    }
    if (!hasAssistant && startedAt == null && finishedAt == null) return null
    val outcome = when {
        hasFailed -> ChatTurnOutcome.Failed
        hasInterrupted -> ChatTurnOutcome.Interrupted
        hasCancelled -> ChatTurnOutcome.Cancelled
        else -> ChatTurnOutcome.Completed
    }
    return ChatTurnSummary(
        startedAt = startedAt,
        finishedAt = finishedAt,
        hasAssistant = hasAssistant,
        tokensIn = tokensIn,
        tokensOut = tokensOut,
        cacheRead = cacheRead,
        cacheWrite = cacheWrite,
        outcome = outcome,
    )
}

private fun ChatMessage.isAssistantTurnMessage(): Boolean =
    role != "user" && role != "status" && role != "cancel"

private data class TimelineTokenTotals(
    val tokensIn: Long?,
    val tokensOut: Long?,
    val cacheRead: Long?,
    val cacheWrite: Long?,
)

private fun aggregateTimelineTokens(timeline: List<ChatTimelineItem>): TimelineTokenTotals {
    var tokensIn: Long? = null
    var tokensOut: Long? = null
    var cacheRead: Long? = null
    var cacheWrite: Long? = null
    for (entry in timeline) {
        if (entry !is ChatTimelineItem.Message) continue
        val message = entry.message
        if (!message.isAssistantTurnMessage()) continue
        message.tokensIn?.let { tokensIn = (tokensIn ?: 0L) + it }
        message.tokensOut?.let { tokensOut = (tokensOut ?: 0L) + it }
        message.cacheRead?.let { cacheRead = (cacheRead ?: 0L) + it }
        message.cacheWrite?.let { cacheWrite = (cacheWrite ?: 0L) + it }
    }
    return TimelineTokenTotals(
        tokensIn = tokensIn,
        tokensOut = tokensOut,
        cacheRead = cacheRead,
        cacheWrite = cacheWrite,
    )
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

internal fun formatSessionTime(createdAt: Long?): String? {
    if (createdAt == null || createdAt <= 0L) return null
    return runCatching {
        java.text.SimpleDateFormat("yyyy-MM-dd HH:mm", java.util.Locale.getDefault())
            .format(java.util.Date(createdAt))
    }.getOrDefault(createdAt.toString())
}
