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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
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
import androidx.compose.ui.platform.LocalClipboardManager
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
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.AragentPill
import dev.aragent.core.ui.AragentSpacingTokens
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.ErrorStateCard
import dev.aragent.core.ui.ListRowItem
import dev.aragent.core.ui.LoadingRow

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AgentChatScreen(viewModel: AgentChatViewModel) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    var modelPickerOpen by rememberSaveable { mutableStateOf(false) }
    var menuOpen by rememberSaveable { mutableStateOf(false) }
    var actionMessage by remember { mutableStateOf<ChatMessage?>(null) }
    val canMutateSession = state.connected && !state.connecting && !state.running && !state.sessionBusy
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val copyMessage: (ChatMessage) -> Unit = { message ->
        clipboard.setText(AnnotatedString(message.text))
    }
    Scaffold(
        topBar = {
            if (state.providerOpen) {
                TopAppBar(
                    title = { Text("Providers") },
                    navigationIcon = {
                        TextButton(onClick = viewModel::closeProviders) {
                            Text("Back")
                        }
                    },
                )
            } else {
                TopAppBar(
                    title = {
                        Column(verticalArrangement = Arrangement.Center) {
                            Text(
                                text = "Aragent",
                                style = MaterialTheme.typography.titleMedium,
                                maxLines = 1,
                            )
                            Text(
                                text = if (state.running) "running" else state.status,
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
                            text = state.model.ifBlank { "Select model" },
                            onClick = if (state.connected && !state.connecting) {
                                { modelPickerOpen = true }
                            } else {
                                null
                            },
                            modifier = Modifier
                                .widthIn(max = 150.dp)
                                .semantics {
                                    contentDescription = "Model: ${state.model.ifBlank { "none" }}"
                                },
                        )
                        Box {
                            IconButton(onClick = { menuOpen = true }) {
                                Icon(
                                    imageVector = Icons.Outlined.MoreVert,
                                    contentDescription = "More actions",
                                )
                            }
                            DropdownMenu(
                                expanded = menuOpen,
                                onDismissRequest = { menuOpen = false },
                            ) {
                                Text(
                                    text = state.sessionId?.let { "Session $it" } ?: "No session",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier
                                        .widthIn(max = 220.dp)
                                        .padding(horizontal = 12.dp, vertical = 6.dp),
                                )
                                DropdownMenuItem(
                                    text = { Text("Sessions") },
                                    onClick = {
                                        menuOpen = false
                                        viewModel.openSessions()
                                    },
                                    enabled = canMutateSession,
                                )
                                DropdownMenuItem(
                                    text = { Text("New session") },
                                    onClick = {
                                        menuOpen = false
                                        viewModel.newSession()
                                    },
                                    enabled = canMutateSession,
                                )
                                DropdownMenuItem(
                                    text = { Text("Providers") },
                                    onClick = {
                                        menuOpen = false
                                        viewModel.openProviders()
                                    },
                                    enabled = canMutateSession,
                                )
                                DropdownMenuItem(
                                    text = { Text("Refresh models") },
                                    onClick = {
                                        menuOpen = false
                                        viewModel.refreshModels()
                                    },
                                    enabled = state.connected && !state.connecting,
                                )
                                if (state.running) {
                                    DropdownMenuItem(
                                        text = { Text("Cancel turn") },
                                        onClick = {
                                            menuOpen = false
                                            viewModel.cancelTurn()
                                        },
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
                        Column(horizontalAlignment = Alignment.CenterHorizontally) {
                            CircularProgressIndicator(
                                modifier = Modifier
                                    .size(AragentSpacingTokens.xxl)
                                    .semantics { contentDescription = "Connecting to router and server" },
                            )
                            Text(
                                text = "Connecting to router and server…",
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
            SessionsDialog(state, viewModel)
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
private fun MessageActionsDialog(
    message: ChatMessage,
    onCopy: () -> Unit,
    onDismiss: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Message actions") },
        text = {
            Text(
                text = message.text,
                style = MaterialTheme.typography.bodySmall,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
            )
        },
        confirmButton = {
            TextButton(onClick = onCopy) {
                Icon(
                    imageVector = AragentIcons.Outlined.ContentCopy,
                    contentDescription = null,
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = "Copy",
                    modifier = Modifier.padding(start = AragentSpacingTokens.xs),
                )
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("Cancel")
            }
        },
    )
}

@Composable
private fun ApprovalDialog(
    approval: UiApproval,
    error: String?,
    submitting: Boolean,
    onRespond: (Boolean) -> Unit,
) {
    AlertDialog(
        onDismissRequest = {},
        title = { Text("Approval required") },
        text = {
            Column(
                modifier = Modifier
                    .verticalScroll(rememberScrollState())
                    .heightIn(max = 240.dp),
            ) {
                Text(approval.tool, fontWeight = FontWeight.SemiBold)
                Text(
                    approval.summary,
                    modifier = Modifier.padding(top = AragentSpacingTokens.sm),
                )
                if (error != null) {
                    Text(
                        text = error,
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(top = AragentSpacingTokens.sm),
                    )
                }
            }
        },
        confirmButton = {
            Button(
                onClick = { onRespond(true) },
                enabled = !submitting,
            ) {
                Text("Allow")
            }
        },
        dismissButton = {
            TextButton(
                onClick = { onRespond(false) },
                enabled = !submitting,
            ) {
                Text("Deny")
            }
        },
    )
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
    Column(modifier = Modifier.fillMaxSize()) {
        val error = state.error
        if (!state.connected && !state.connecting) {
            ErrorStateCard(
                title = "Connection lost",
                message = error ?: "Server unreachable",
                actionLabel = "Retry",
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
                    .semantics { contentDescription = "Assistant is responding" },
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
                        text = "No messages yet — type below to start",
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
            placeholder = if (state.model.isBlank()) "Select a model to send" else "Message",
            onDraftChange = viewModel::updateInput,
            onSend = viewModel::sendMessage,
            onAbort = viewModel::cancelTurn,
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
    val label = if (cancelled) "Cancelled" else "Status"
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
            .semantics { contentDescription = "$label: ${message.text}" },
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

@Composable
private fun SessionsDialog(state: AgentChatUiState, viewModel: AgentChatViewModel) {
    var deleteTarget by remember { mutableStateOf<UiSession?>(null) }
    val canMutate = state.connected &&
        !state.connecting &&
        !state.running &&
        !state.sessionsLoading &&
        !state.sessionBusy
    AlertDialog(
        onDismissRequest = viewModel::closeSessions,
        title = { Text("Sessions") },
        text = {
            Column(modifier = Modifier.verticalScroll(rememberScrollState())) {
                val error = state.error
                if (error != null) {
                    Text(
                        text = error,
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(bottom = AragentSpacingTokens.sm),
                    )
                }
                when {
                    state.sessionsLoading && state.sessions.isEmpty() -> {
                        LoadingRow(label = "Loading sessions…")
                    }
                    state.sessions.isEmpty() -> {
                        Text("No sessions yet")
                    }
                    else -> {
                        LazyColumn(
                            modifier = Modifier.heightIn(max = 320.dp),
                            verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs),
                        ) {
                            items(state.sessions, key = { it.id }) { session ->
                                ListRowItem(
                                    title = session.id,
                                    meta = buildString {
                                        append(formatSessionTime(session.createdAt))
                                        if (session.id == state.sessionId) {
                                            append(" · Current")
                                        }
                                    },
                                    selected = session.id == state.sessionId,
                                    trailing = {
                                        TextButton(
                                            onClick = { viewModel.openSession(session.id) },
                                            enabled = canMutate,
                                        ) {
                                            Text("Open")
                                        }
                                        TextButton(
                                            onClick = { deleteTarget = session },
                                            enabled = canMutate,
                                        ) {
                                            Text(
                                                text = "Delete",
                                                color = MaterialTheme.colorScheme.error,
                                            )
                                        }
                                    },
                                )
                            }
                        }
                        if (state.sessionsLoading) {
                            LoadingRow(label = "Refreshing sessions…")
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = viewModel::closeSessions) { Text("Close") }
        },
    )
    val target = deleteTarget
    if (target != null) {
        AlertDialog(
            onDismissRequest = { deleteTarget = null },
            title = { Text("Delete session?") },
            text = {
                Text("Delete ${target.id}? Its history will be removed from this device.")
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        viewModel.deleteSession(target.id)
                        deleteTarget = null
                    },
                    enabled = canMutate,
                ) {
                    Text("Delete", color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = {
                TextButton(onClick = { deleteTarget = null }) { Text("Cancel") }
            },
        )
    }
}

private fun formatSessionTime(createdAt: Long): String {
    if (createdAt <= 0L) return "unknown time"
    return runCatching {
        java.text.SimpleDateFormat("yyyy-MM-dd HH:mm", java.util.Locale.getDefault())
            .format(java.util.Date(createdAt))
    }.getOrDefault(createdAt.toString())
}
