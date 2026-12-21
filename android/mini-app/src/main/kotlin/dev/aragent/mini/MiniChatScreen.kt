package dev.aragent.mini

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.aragent.core.ui.AragentSpacingTokens
import dev.aragent.core.ui.ErrorStateCard
import dev.aragent.core.ui.LoadingRow

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MiniChatScreen(viewModel: MiniChatViewModel) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Mini Agent") },
                actions = {
                    TextButton(
                        onClick = viewModel::openSessions,
                        enabled = state.connected && !state.running && !state.connecting && !state.sessionBusy,
                    ) {
                        Text("Sessions")
                    }
                    TextButton(
                        onClick = viewModel::newSession,
                        enabled = state.connected && !state.running && !state.connecting && !state.sessionBusy,
                    ) {
                        Text("New")
                    }
                    if (state.running) {
                        TextButton(onClick = viewModel::cancelTurn) { Text("Cancel") }
                    }
                },
            )
        },
    ) { padding ->
        Column(
            modifier = Modifier.fillMaxSize().padding(padding).imePadding(),
        ) {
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
                else -> ChatContent(state, viewModel)
            }
        }
        if (state.sessionsOpen) {
            SessionsDialog(state, viewModel)
        }
        val approval = state.approval
        if (approval != null) {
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
                        state.error?.let { message ->
                            Text(
                                text = message,
                                color = MaterialTheme.colorScheme.error,
                                style = MaterialTheme.typography.bodySmall,
                                modifier = Modifier.padding(top = AragentSpacingTokens.sm),
                            )
                        }
                    }
                },
                confirmButton = {
                    Button(
                        onClick = { viewModel.respondApproval(true) },
                        enabled = !state.approvalSubmitting,
                    ) {
                        Text("Allow")
                    }
                },
                dismissButton = {
                    TextButton(
                        onClick = { viewModel.respondApproval(false) },
                        enabled = !state.approvalSubmitting,
                    ) {
                        Text("Deny")
                    }
                },
            )
        }
    }
}

@Composable
private fun ChatContent(state: MiniChatUiState, viewModel: MiniChatViewModel) {
    val listState = rememberLazyListState()
    val lastMessage = state.messages.lastOrNull()
    LaunchedEffect(state.sessionId, lastMessage?.id) {
        if (state.messages.isNotEmpty()) {
            listState.scrollToItem(state.messages.lastIndex)
        }
    }
    Column(modifier = Modifier.fillMaxSize()) {
        if (state.sessionId != null) {
            Text(
                text = "session ${state.sessionId} · ${state.status}",
                style = MaterialTheme.typography.labelMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(
                    horizontal = AragentSpacingTokens.lg,
                    vertical = AragentSpacingTokens.xs,
                ),
            )
        }
        OutlinedTextField(
            value = state.model,
            onValueChange = viewModel::selectModel,
            label = { Text("Model id") },
            singleLine = true,
            enabled = state.connected,
            isError = state.connected && state.model.isBlank(),
            supportingText = if (state.connected && state.model.isBlank()) {
                { Text("Select or enter a model id") }
            } else {
                null
            },
            modifier = Modifier.fillMaxWidth().padding(
                horizontal = AragentSpacingTokens.lg,
                vertical = AragentSpacingTokens.xs,
            ),
        )
        if (state.models.isNotEmpty()) {
            LazyRow(
                contentPadding = PaddingValues(
                    horizontal = AragentSpacingTokens.lg,
                    vertical = AragentSpacingTokens.xs,
                ),
                horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
            ) {
                items(state.models, key = { it }) { model ->
                    FilterChip(
                        selected = state.model == model,
                        onClick = { viewModel.selectModel(model) },
                        enabled = state.connected,
                        label = { Text(model) },
                    )
                }
            }
        }
        val error = state.error
        if (!state.connected && !state.connecting) {
            ErrorStateCard(
                title = "Connection lost",
                message = error ?: "Server unreachable",
                actionLabel = "Retry",
                onAction = viewModel::reconnect,
                modifier = Modifier.padding(
                    horizontal = AragentSpacingTokens.lg,
                    vertical = AragentSpacingTokens.sm,
                ),
            )
        } else if (error != null) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(
                    horizontal = AragentSpacingTokens.lg,
                    vertical = AragentSpacingTokens.xs,
                ),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
            ) {
                Text(
                    text = error,
                    color = MaterialTheme.colorScheme.error,
                    modifier = Modifier
                        .weight(1f)
                        .semantics { contentDescription = "Error: $error" },
                )
                TextButton(onClick = viewModel::dismissError) { Text("Dismiss") }
            }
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
            contentPadding = PaddingValues(AragentSpacingTokens.lg),
            verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
        ) {
            if (state.messages.isEmpty()) {
                item {
                    Text(
                        text = "No messages yet — type below to start",
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            items(state.messages, key = { it.id }) { message ->
                MessageRow(message)
            }
        }
        Row(
            modifier = Modifier.fillMaxWidth().padding(AragentSpacingTokens.md),
            verticalAlignment = Alignment.Bottom,
            horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
        ) {
            OutlinedTextField(
                value = state.input,
                onValueChange = viewModel::updateInput,
                label = { Text("Message") },
                enabled = state.connected,
                maxLines = 5,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                keyboardActions = KeyboardActions(onSend = { viewModel.sendMessage() }),
                modifier = Modifier.weight(1f),
            )
            Button(
                onClick = viewModel::sendMessage,
                enabled = state.connected &&
                    state.sessionId != null &&
                    !state.running &&
                    state.input.isNotBlank() &&
                    state.model.isNotBlank(),
            ) {
                Text("Send")
            }
        }
    }
}

@Composable
private fun MessageRow(message: UiMessage) {
    val containerColor = when (message.role) {
        "user" -> MaterialTheme.colorScheme.primaryContainer
        "assistant" -> MaterialTheme.colorScheme.surfaceVariant
        "tool" -> MaterialTheme.colorScheme.surfaceContainerHigh
        "status" -> MaterialTheme.colorScheme.errorContainer
        "cancel" -> MaterialTheme.colorScheme.surfaceVariant
        else -> MaterialTheme.colorScheme.surface
    }
    val label = when (message.role) {
        "user" -> "You"
        "assistant" -> "Assistant"
        "tool" -> "Tool"
        "status" -> "Status"
        "cancel" -> "Cancelled"
        else -> message.role
    }
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = containerColor),
    ) {
        Column(modifier = Modifier.padding(12.dp)) {
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.SemiBold,
            )
            SelectionContainer {
                Text(
                    text = message.text,
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.padding(top = AragentSpacingTokens.xs),
                )
            }
        }
    }
}

@Composable
private fun SessionsDialog(state: MiniChatUiState, viewModel: MiniChatViewModel) {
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
                                Row(
                                    modifier = Modifier.fillMaxWidth().padding(
                                        vertical = AragentSpacingTokens.xs,
                                    ),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(
                                        AragentSpacingTokens.xs,
                                    ),
                                ) {
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text(
                                            text = session.id,
                                            style = MaterialTheme.typography.bodyMedium,
                                            fontWeight = FontWeight.SemiBold,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                        Row(
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(
                                                AragentSpacingTokens.xs,
                                            ),
                                        ) {
                                            Text(
                                                text = formatSessionTime(session.createdAt),
                                                style = MaterialTheme.typography.labelMedium,
                                            )
                                            if (session.id == state.sessionId) {
                                                Text(
                                                    text = "Current",
                                                    style = MaterialTheme.typography.labelMedium,
                                                    color = MaterialTheme.colorScheme.primary,
                                                )
                                            }
                                        }
                                    }
                                    Row(
                                        horizontalArrangement = Arrangement.spacedBy(
                                            AragentSpacingTokens.xs,
                                        ),
                                    ) {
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
                                    }
                                }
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
