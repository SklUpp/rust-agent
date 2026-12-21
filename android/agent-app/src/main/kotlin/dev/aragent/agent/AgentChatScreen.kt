package dev.aragent.agent

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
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
import dev.aragent.core.chatui.ChatComposerCore
import dev.aragent.core.chatui.ChatMessage
import dev.aragent.core.chatui.ChatModelOption
import dev.aragent.core.chatui.ChatTimelineItem
import dev.aragent.core.chatui.ModelPickerSheet
import dev.aragent.core.chatui.ToolExecutionCard
import dev.aragent.core.chatui.UserMessageBubble
import dev.aragent.core.routerui.RouterScreen
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentPill
import dev.aragent.core.ui.AragentSpacingTokens
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.ErrorStateCard

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AgentChatScreen(viewModel: AgentChatViewModel) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    var modelPickerOpen by rememberSaveable { mutableStateOf(false) }
    var menuOpen by rememberSaveable { mutableStateOf(false) }
    var sessionInfoOpen by rememberSaveable { mutableStateOf(false) }
    var actionMessage by remember { mutableStateOf<ChatMessage?>(null) }
    val canMutateSession = state.connected &&
        !state.connecting &&
        !state.running &&
        !state.sessionBusy &&
        !state.sessionsLoading
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val copyMessage: (ChatMessage) -> Unit = { message ->
        clipboard.setText(AnnotatedString(message.text))
    }
    val modelNone = stringResource(R.string.model_none)
    val modelPillText = if (state.model.isBlank()) {
        stringResource(R.string.model_select_placeholder)
    } else {
        state.model
    }
    val modelPillDescription = stringResource(
        R.string.model_pill_description,
        if (state.model.isBlank()) modelNone else state.model,
    )
    val contextLabel = sessionContextLabel(state)
    val statusLabel = agentStatusLabel(state)
    val menuSessionId = state.sessionId?.takeIf { it.isNotBlank() }
    val menuSessionTitle = if (menuSessionId == null) {
        stringResource(R.string.context_no_session)
    } else {
        stringResource(R.string.context_session, shortSessionId(menuSessionId))
    }
    Scaffold(
        topBar = {
            if (state.providerOpen) {
                TopAppBar(
                    title = { Text(stringResource(R.string.providers_title)) },
                    navigationIcon = {
                        TextButton(
                            onClick = viewModel::closeProviders,
                            modifier = Modifier.heightIn(min = AragentDimensTokens.touchTarget),
                        ) {
                            Text(stringResource(R.string.back))
                        }
                    },
                )
            } else {
                TopAppBar(
                    title = {
                        Column(verticalArrangement = Arrangement.Center) {
                            Text(
                                text = stringResource(R.string.app_title),
                                style = MaterialTheme.typography.titleMedium,
                                maxLines = 1,
                            )
                            Text(
                                text = stringResource(
                                    R.string.topbar_context_status,
                                    contextLabel,
                                    statusLabel,
                                ),
                                style = MaterialTheme.typography.labelSmall,
                                color = if (state.running) {
                                    MaterialTheme.colorScheme.primary
                                } else {
                                    MaterialTheme.colorScheme.onSurfaceVariant
                                },
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    },
                    actions = {
                        AragentPill(
                            text = modelPillText,
                            onClick = if (state.connected && !state.connecting) {
                                { modelPickerOpen = true }
                            } else {
                                null
                            },
                            modifier = Modifier
                                .widthIn(max = 150.dp)
                                .semantics { contentDescription = modelPillDescription },
                        )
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
                                Column(
                                    modifier = Modifier.padding(
                                        horizontal = AragentSpacingTokens.md,
                                        vertical = AragentSpacingTokens.xs,
                                    ),
                                ) {
                                    Text(
                                        text = menuSessionTitle,
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                    val workspace = state.sessionInfo.workspace
                                    if (workspace.isNotBlank()) {
                                        Text(
                                            text = stringResource(
                                                R.string.workspace_meta,
                                                workspaceDisplayName(workspace),
                                            ),
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                }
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
            }
        },
    ) { padding ->
        BackHandler(enabled = state.providerOpen) {
            viewModel.closeProviders()
        }
        Column(
            modifier = Modifier.fillMaxSize().padding(padding),
        ) {
            if (state.providerOpen) {
                RouterScreen(
                    state = state.router,
                    managementKey = remember(state.providerOpen) {
                        viewModel.providerManagementSecret()
                    },
                    onStart = viewModel::startRouter,
                    onStop = viewModel::stopRouter,
                    onRefresh = viewModel::refreshRouterStatus,
                    onDismissError = viewModel::dismissRouterError,
                    modifier = Modifier.fillMaxSize(),
                )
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
                        onCopyMessage = copyMessage,
                        onOpenMessageActions = { message -> actionMessage = message },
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
        val approval = state.approval
        if (approval != null) {
            ApprovalDialog(
                approval = approval,
                error = state.error,
                submitting = state.approvalSubmitting,
                onRespond = viewModel::respondApproval,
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
        val selectedMessage = actionMessage
        if (selectedMessage != null) {
            MessageActionsDialog(
                message = selectedMessage,
                onCopy = {
                    copyMessage(selectedMessage)
                    actionMessage = null
                },
                onDismiss = { actionMessage = null },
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
    onCopyMessage: (ChatMessage) -> Unit,
    onOpenMessageActions: (ChatMessage) -> Unit,
) {
    val listState = rememberLazyListState()
    val lastEntryKey = state.timeline.lastOrNull()?.key
    LaunchedEffect(state.sessionId, state.timeline.size, lastEntryKey) {
        if (state.timeline.isNotEmpty()) {
            listState.scrollToItem(state.timeline.lastIndex)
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
                horizontal = AragentSpacingTokens.md,
                vertical = AragentSpacingTokens.sm,
            ),
            verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs),
        ) {
            if (state.timeline.isEmpty()) {
                item(key = "empty-state") {
                    Text(
                        text = emptyLabel,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(vertical = AragentSpacingTokens.md),
                    )
                }
            }
            items(state.timeline, key = { it.key }) { entry ->
                when (entry) {
                    is ChatTimelineItem.Message -> TimelineMessage(
                        message = entry.message,
                        onCopy = onCopyMessage,
                        onOpenActions = onOpenMessageActions,
                    )
                    is ChatTimelineItem.Tool -> ToolExecutionCard(tool = entry.tool)
                    is ChatTimelineItem.BashResult -> Unit
                }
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
        )
    }
}

@Composable
private fun TimelineMessage(
    message: ChatMessage,
    onCopy: (ChatMessage) -> Unit,
    onOpenActions: (ChatMessage) -> Unit,
) {
    when (message.role) {
        "user" -> UserMessageBubble(
            message = message,
            onContextRequest = onOpenActions,
        )
        "assistant" -> AssistantMessageCard(
            message = message,
            onCopyRequest = onCopy,
            onContextRequest = onOpenActions,
        )
        "status", "cancel" -> TimelineNotice(message)
        else -> AssistantMessageCard(
            message = message,
            onCopyRequest = onCopy,
            onContextRequest = onOpenActions,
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
