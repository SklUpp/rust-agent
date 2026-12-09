package dev.aragent.feature.sessions

import dev.aragent.core.ui.AragentIcons

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.Star
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenuBox
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ExposedDropdownMenuAnchorType
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.EmptyStateCard
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.NoticeBanner
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone
import java.text.SimpleDateFormat
import java.io.File
import java.util.Date
import java.util.Locale

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SessionsScreen(
    state: SessionsUiState,
    onNewSession: () -> Unit,
    onSwitchSession: (String) -> Unit,
    onSetModel: (String, String) -> Unit,
    onBranch: (String) -> Unit,
    onRefresh: () -> Unit,
    onLoadModels: () -> Unit,
    onSelectSession: (String) -> Unit,
    onResumeSelected: () -> Unit,
    onForkSelected: () -> Unit,
    onOpenChat: () -> Unit,
    onDismissError: () -> Unit,
    onDismissStatus: () -> Unit,
    onRenameSession: (String) -> Unit = {},
    onDeleteSession: (String) -> Unit = {},
    onExportHtml: () -> Unit = {},
    onCompactSession: () -> Unit = {},
    onHandoff: (String?) -> Unit = {},
    onToggleWorkspaceFilter: (Boolean) -> Unit = {},
    onSearchQueryChange: (String) -> Unit = {},
    onTogglePin: (String) -> Unit = {},
    onMoveSession: (String) -> Unit = {},
    onExportZip: (suspend (File) -> Unit) -> Unit = {},
    modifier: Modifier = Modifier,
) {
    var pathInput by rememberSaveable { mutableStateOf("") }
    var branchInput by rememberSaveable { mutableStateOf("") }
    var showAdvanced by rememberSaveable { mutableStateOf(false) }
    var deleteTarget by remember { mutableStateOf<SessionEntry?>(null) }
    var actionTarget by remember { mutableStateOf<SessionEntry?>(null) }
    var renameTarget by remember { mutableStateOf<SessionEntry?>(null) }
    var renameInput by remember { mutableStateOf("") }
    var actionMoveTarget by remember { mutableStateOf<SessionEntry?>(null) }
    var actionMoveInput by remember { mutableStateOf("") }
    val hasAnyCwd = remember(state.sessions) { state.sessions.any { !it.cwd.isNullOrBlank() } }
    val visibleSessions = state.visibleSessions
    val filterCurrentWorkspace = state.filterByWorkspace
    val showWorkspaceFilter = state.activeWorkspaceCanonicalPath != null && hasAnyCwd
    val dateFormatter = remember { SimpleDateFormat("MMM d, HH:mm", Locale.getDefault()) }
    val context = androidx.compose.ui.platform.LocalContext.current
    val zipExportLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.CreateDocument("application/zip"),
    ) { uri ->
        if (uri != null) {
            val resolver = context.applicationContext.contentResolver
            onExportZip { tempFile ->
                resolver.openOutputStream(uri)?.use { destination ->
                    tempFile.inputStream().use { source -> source.copyTo(destination) }
                    destination.flush()
                } ?: throw java.io.IOException("Unable to open destination document")
            }
        }
    }

    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        state.error?.let { message ->
            item(key = "error") {
                ErrorBannerCard(
                    errorText = message,
                    onDismiss = onDismissError,
                    actionLabel = "Refresh",
                    onAction = onRefresh,
                )
            }
        }

        state.status?.let { message ->
            item(key = "status") {
                NoticeBanner(text = message, onDismiss = onDismissStatus)
            }
        }

        item(key = "active-session") {
            ActiveSessionCard(
                state = state,
                onNewSession = onNewSession,
                onForkSelected = onForkSelected,
                onRefresh = onRefresh,
                onOpenChat = onOpenChat,
                onRenameSession = onRenameSession,
                onExportHtml = onExportHtml,
                onCompactSession = onCompactSession,
                onHandoff = onHandoff,
                onMoveSession = onMoveSession,
                onExportZip = {
                    zipExportLauncher.launch(
                        "aragent-session-${System.currentTimeMillis()}.zip",
                    )
                },
            )
        }

        item(key = "history-header") {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.History,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(18.dp),
                    )
                    Text(
                        text = "Saved sessions (${visibleSessions.size})",
                        style = MaterialTheme.typography.titleSmall,
                    )
                }
                if (showWorkspaceFilter) {
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        FilterChip(
                            selected = !filterCurrentWorkspace,
                            onClick = { onToggleWorkspaceFilter(false) },
                            label = { Text("All") },
                        )
                        FilterChip(
                            selected = filterCurrentWorkspace,
                            onClick = { onToggleWorkspaceFilter(true) },
                            label = { Text("Project") },
                        )
                    }
                }
            }
        }

        item(key = "session-search") {
            OutlinedTextField(
                value = state.searchQuery,
                onValueChange = onSearchQueryChange,
                modifier = Modifier.fillMaxWidth(),
                singleLine = true,
                label = { Text("Search sessions") },
                leadingIcon = {
                    Icon(
                        imageVector = Icons.Outlined.Search,
                        contentDescription = null,
                        modifier = Modifier.size(18.dp),
                    )
                },
                trailingIcon = {
                    if (state.searchQuery.isNotEmpty()) {
                        IconButton(onClick = { onSearchQueryChange("") }) {
                            Icon(
                                imageVector = Icons.Outlined.Close,
                                contentDescription = "Clear search",
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                },
            )
        }

        if (visibleSessions.isEmpty()) {
            item(key = "sessions-empty") {
                EmptyStateCard(
                    icon = AragentIcons.Outlined.History,
                    title = if (filterCurrentWorkspace && state.sessions.isNotEmpty()) {
                        "No sessions for this project"
                    } else {
                        "No saved sessions yet"
                    },
                    subtitle = if (filterCurrentWorkspace && state.sessions.isNotEmpty()) {
                        "Switch to All to see sessions from other workspaces."
                    } else {
                        "Send a message in Chat or create a new session to see conversation history here."
                    },
                    actionLabel = if (filterCurrentWorkspace && state.sessions.isNotEmpty()) "Show all" else "Open Chat",
                    onAction = if (filterCurrentWorkspace && state.sessions.isNotEmpty()) {
                        { onToggleWorkspaceFilter(false) }
                    } else {
                        onOpenChat
                    },
                )
            }
        } else {
            items(visibleSessions, key = { it.path }) { session ->
                val isSelected = session.path == state.selectedSessionPath
                val isCurrent = session.path == state.sessionFile
                val displayName = session.name.ifBlank {
                    session.path.substringAfterLast('/').removeSuffix(".jsonl")
                }
                Surface(
                    color = if (isCurrent) {
                        MaterialTheme.colorScheme.secondaryContainer
                    } else {
                        MaterialTheme.colorScheme.surfaceContainerLow
                    },
                    shape = MaterialTheme.shapes.medium,
                    modifier = Modifier
                        .fillMaxWidth()
                        .combinedClickable(
                            onClick = { onSwitchSession(session.path) },
                            onLongClick = { actionTarget = session },
                        ),
                ) {
                    Column(
                        modifier = Modifier.padding(14.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = displayName,
                                style = MaterialTheme.typography.titleSmall,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                val pinned = session.path in state.pinnedPaths
                                if (pinned) {
                                    StatusPill(label = "Pinned", tone = StatusTone.Info)
                                }
                                if (isCurrent) {
                                    StatusPill(label = "Active", tone = StatusTone.Success)
                                } else if (isSelected) {
                                    StatusPill(label = "Selected", tone = StatusTone.Neutral)
                                }
                            }
                        }
                        Text(
                            text = buildString {
                                session.cwd?.let { cwd ->
                                    append(cwd.trimEnd('/').substringAfterLast('/').ifBlank { cwd })
                                    append(" · ")
                                }
                                append(session.path.substringAfterLast('/'))
                                append(" · ")
                                append(formatSizeKb(session.sizeKb))
                                if (session.modified > 0L) {
                                    append(" · ")
                                    append(dateFormatter.format(Date(session.modified)))
                                }
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            overflow = TextOverflow.Ellipsis,
                        )

                    }
                }
            }
        }

        item(key = "advanced-section") {
            Surface(
                color = MaterialTheme.colorScheme.surfaceContainerLow,
                shape = MaterialTheme.shapes.medium,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(modifier = Modifier.padding(14.dp)) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { showAdvanced = !showAdvanced },
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Settings,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(18.dp),
                            )
                            Text("Advanced session controls", style = MaterialTheme.typography.titleSmall)
                        }
                        Icon(
                            imageVector = if (showAdvanced) AragentIcons.Outlined.ExpandLess else AragentIcons.Outlined.ExpandMore,
                            contentDescription = null,
                        )
                    }
                    AnimatedVisibility(visible = showAdvanced) {
                        Column(
                            modifier = Modifier.padding(top = 12.dp),
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                OutlinedTextField(
                                    value = pathInput,
                                    onValueChange = { pathInput = it },
                                    modifier = Modifier.weight(1f),
                                    label = { Text("Session file path") },
                                    singleLine = true,
                                )
                                FilledTonalButton(
                                    onClick = { onSwitchSession(pathInput) },
                                    enabled = pathInput.isNotBlank(),
                                ) { Text("Switch") }
                            }
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween,
                            ) {
                                Text(
                                    text = "Branch points (${state.branchPoints.size})",
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                IconButton(onClick = onRefresh, modifier = Modifier.size(28.dp)) {
                                    Icon(
                                        imageVector = Icons.Outlined.Refresh,
                                        contentDescription = "Refresh branch points",
                                        modifier = Modifier.size(16.dp),
                                    )
                                }
                            }
                            when {
                                state.loadingBranchPoints -> Text(
                                    text = "Loading branch points…",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                state.branchPoints.isEmpty() -> Text(
                                    text = "No user messages on this branch yet.",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                else -> Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                    state.branchPoints.forEach { point ->
                                        Surface(
                                            color = MaterialTheme.colorScheme.surfaceContainerHigh,
                                            shape = MaterialTheme.shapes.small,
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .clickable { onBranch(point.entryId) },
                                        ) {
                                            Row(
                                                modifier = Modifier.padding(10.dp),
                                                verticalAlignment = Alignment.CenterVertically,
                                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                            ) {
                                                Column(
                                                    modifier = Modifier.weight(1f),
                                                    verticalArrangement = Arrangement.spacedBy(2.dp),
                                                ) {
                                                    Text(
                                                        text = point.text
                                                            .replace('\n', ' ')
                                                            .trim()
                                                            .ifBlank { "(empty message)" },
                                                        style = MaterialTheme.typography.bodySmall,
                                                        maxLines = 2,
                                                        overflow = TextOverflow.Ellipsis,
                                                    )
                                                    Text(
                                                        text = point.entryId,
                                                        style = MaterialTheme.typography.labelSmall,
                                                        fontFamily = FontFamily.Monospace,
                                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                        maxLines = 1,
                                                        overflow = TextOverflow.Ellipsis,
                                                    )
                                                }
                                                Icon(
                                                    imageVector = AragentIcons.Outlined.CallSplit,
                                                    contentDescription = null,
                                                    modifier = Modifier.size(16.dp),
                                                    tint = MaterialTheme.colorScheme.primary,
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                OutlinedTextField(
                                    value = branchInput,
                                    onValueChange = { branchInput = it },
                                    modifier = Modifier.weight(1f),
                                    label = { Text("Branch entry ID (manual)") },
                                    singleLine = true,
                                )
                                FilledTonalButton(
                                    onClick = { onBranch(branchInput) },
                                    enabled = branchInput.isNotBlank(),
                                ) { Text("Branch") }
                            }
                        }
                    }
                }
            }
        }
    }

    deleteTarget?.let { session ->
        val name = session.name.ifBlank {
            session.path.substringAfterLast('/').removeSuffix(".jsonl")
        }
        AlertDialog(
            onDismissRequest = { deleteTarget = null },
            title = { Text("Delete session?") },
            text = {
                Text(
                    "Delete \"$name\" (${formatSizeKb(session.sizeKb)})? " +
                        "The session file is removed permanently.",
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        deleteTarget = null
                        onDeleteSession(session.path)
                    },
                ) { Text("Delete") }
            },
            dismissButton = {
                TextButton(onClick = { deleteTarget = null }) { Text("Cancel") }
            },
        )
    }

    actionTarget?.let { session ->
        val isCurrent = session.path == state.sessionFile
        val pinned = session.path in state.pinnedPaths
        val name = session.name.ifBlank {
            session.path.substringAfterLast('/').removeSuffix(".jsonl")
        }
        ModalBottomSheet(onDismissRequest = { actionTarget = null }) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp)
                    .padding(bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(name, style = MaterialTheme.typography.titleSmall, maxLines = 1)
                Text(
                    text = session.path,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                HorizontalDivider(modifier = Modifier.padding(vertical = 6.dp))
                SessionSheetAction("Resume") {
                    actionTarget = null
                    onSwitchSession(session.path)
                }
                SessionSheetAction("Fork") {
                    actionTarget = null
                    onSelectSession(session.path)
                    onForkSelected()
                }
                SessionSheetAction("Rename", enabled = isCurrent) {
                    actionTarget = null
                    renameInput = session.name
                    renameTarget = session
                }
                SessionSheetAction(if (pinned) "Unpin" else "Pin") {
                    actionTarget = null
                    onTogglePin(session.path)
                }
                SessionSheetAction("Move project", enabled = isCurrent) {
                    actionTarget = null
                    actionMoveInput = session.cwd ?: session.path.substringBeforeLast('/')
                    actionMoveTarget = session
                }
                SessionSheetAction("Export HTML", enabled = isCurrent) {
                    actionTarget = null
                    onExportHtml()
                }
                SessionSheetAction("Export .zip", enabled = isCurrent) {
                    actionTarget = null
                    zipExportLauncher.launch(
                        "aragent-session-${System.currentTimeMillis()}.zip",
                    )
                }
                SessionSheetAction("Delete") {
                    actionTarget = null
                    deleteTarget = session
                }
            }
        }
    }

    renameTarget?.let { session ->
        AlertDialog(
            onDismissRequest = { renameTarget = null },
            title = { Text("Rename session") },
            text = {
                OutlinedTextField(
                    value = renameInput,
                    onValueChange = { renameInput = it },
                    singleLine = true,
                    label = { Text("Session name") },
                    modifier = Modifier.fillMaxWidth(),
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        val trimmed = renameInput.trim()
                        if (trimmed.isNotEmpty()) {
                            onRenameSession(trimmed)
                            renameTarget = null
                        }
                    },
                    enabled = renameInput.isNotBlank(),
                ) { Text("Rename") }
            },
            dismissButton = {
                TextButton(onClick = { renameTarget = null }) { Text("Cancel") }
            },
        )
    }

    actionMoveTarget?.let {
        AlertDialog(
            onDismissRequest = { actionMoveTarget = null },
            title = { Text("Move session to project") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = "Update the working directory recorded for this session.",
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    OutlinedTextField(
                        value = actionMoveInput,
                        onValueChange = { actionMoveInput = it },
                        label = { Text("Project directory") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        val target = actionMoveInput.trim()
                        if (target.isNotEmpty()) {
                            onMoveSession(target)
                            actionMoveTarget = null
                        }
                    },
                    enabled = actionMoveInput.isNotBlank(),
                ) { Text("Move") }
            },
            dismissButton = {
                TextButton(onClick = { actionMoveTarget = null }) { Text("Cancel") }
            },
        )
    }
}

@Composable
private fun SessionSheetAction(
    label: String,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    TextButton(
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Text(label, modifier = Modifier.fillMaxWidth())
    }
}

@Composable
private fun ActiveSessionCard(
    state: SessionsUiState,
    onNewSession: () -> Unit,
    onForkSelected: () -> Unit,
    onRefresh: () -> Unit,
    onOpenChat: () -> Unit,
    onRenameSession: (String) -> Unit,
    onExportHtml: () -> Unit,
    onCompactSession: () -> Unit,
    onHandoff: (String?) -> Unit,
    onMoveSession: (String) -> Unit = {},
    onExportZip: () -> Unit = {},
) {
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    var copiedPath by remember(state.sessionFile) { mutableStateOf(false) }
    var showRename by remember { mutableStateOf(false) }
    var renameInput by remember { mutableStateOf("") }
    var showHandoff by remember { mutableStateOf(false) }
    var handoffInput by remember { mutableStateOf("") }
    var showMove by remember { mutableStateOf(false) }
    var moveInput by remember { mutableStateOf("") }
    var showActions by remember { mutableStateOf(false) }

    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        shape = MaterialTheme.shapes.large,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        text = state.sessionName?.takeIf { it.isNotBlank() } ?: "Current session",
                        style = MaterialTheme.typography.titleMedium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = state.sessionId ?: "Not started",
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    StatusPill(
                        label = if (state.streaming) "Streaming" else "Active",
                        tone = if (state.streaming) StatusTone.Info else StatusTone.Success,
                        loading = state.streaming,
                    )
                    Box {
                        IconButton(
                            onClick = { showActions = true },
                            modifier = Modifier.size(28.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.MoreVert,
                                contentDescription = "Session actions",
                                modifier = Modifier.size(18.dp),
                            )
                        }
                        DropdownMenu(
                            expanded = showActions,
                            onDismissRequest = { showActions = false },
                        ) {
                            DropdownMenuItem(
                                text = { Text("Rename") },
                                onClick = {
                                    showActions = false
                                    renameInput = state.sessionName.orEmpty()
                                    showRename = true
                                },
                            )
                            DropdownMenuItem(
                                text = { Text("Fork") },
                                onClick = {
                                    showActions = false
                                    onForkSelected()
                                },
                                enabled = state.selectedSessionPath != null,
                            )
                            DropdownMenuItem(
                                text = { Text("Compact") },
                                onClick = {
                                    showActions = false
                                    onCompactSession()
                                },
                                enabled = !state.streaming,
                            )
                            DropdownMenuItem(
                                text = { Text("Handoff") },
                                onClick = {
                                    showActions = false
                                    handoffInput = ""
                                    showHandoff = true
                                },
                                enabled = !state.streaming,
                            )
                            DropdownMenuItem(
                                text = { Text("Move project") },
                                onClick = {
                                    showActions = false
                                    moveInput = state.sessionFile?.substringBeforeLast('/').orEmpty()
                                    showMove = true
                                },
                                enabled = !state.sessionId.isNullOrBlank(),
                            )
                            DropdownMenuItem(
                                text = { Text("Export HTML") },
                                onClick = {
                                    showActions = false
                                    onExportHtml()
                                },
                            )
                            DropdownMenuItem(
                                text = { Text(if (state.exportingZip) "Exporting…" else "Export .zip") },
                                onClick = {
                                    showActions = false
                                    onExportZip()
                                },
                                enabled = !state.sessionId.isNullOrBlank() && !state.exportingZip,
                            )
                            DropdownMenuItem(
                                text = { Text("Copy path") },
                                onClick = {
                                    showActions = false
                                    state.sessionFile?.let {
                                        clipboard.setText(AnnotatedString(it))
                                        copiedPath = true
                                    }
                                },
                                enabled = state.sessionFile != null,
                            )
                            DropdownMenuItem(
                                text = { Text("Refresh") },
                                onClick = {
                                    showActions = false
                                    onRefresh()
                                },
                            )
                        }
                    }
                }
            }

            Text(
                text = "Session stats",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                if (state.contextTokens > 0L || state.contextWindow > 0L) {
                    item(key = "context") {
                        StatChip("ctx ${formatTokens(state.contextTokens)}/${formatTokens(state.contextWindow)}")
                    }
                }
                state.thinkingLevel?.let { level ->
                    item(key = "thinking") { StatChip("thinking $level") }
                }
                item(key = "messages") { StatChip("${state.messageCount} messages") }
                item(key = "auto-compact") {
                    StatChip("auto-compact ${if (state.autoCompaction) "on" else "off"}")
                }
                if (state.fastModeEnabled) {
                    item(key = "fast-mode") { StatChip("fast mode") }
                }
            }

            state.sessionFile?.let { file ->
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = file.substringAfterLast('/'),
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.weight(1f),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    TextButton(
                        onClick = {
                            clipboard.setText(AnnotatedString(file))
                            copiedPath = true
                        },
                    ) {
                        Icon(AragentIcons.Outlined.ContentCopy, contentDescription = null, modifier = Modifier.size(14.dp))
                        Spacer(Modifier.width(4.dp))
                        Text(if (copiedPath) "Copied path" else "Copy path")
                    }
                }
            }

            state.exportedHtmlPath?.let { exported ->
                Text(
                    text = "Exported: ${exported.substringAfterLast('/')}",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Button(onClick = onNewSession) {
                    Icon(Icons.Outlined.Add, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(4.dp))
                    Text("New")
                }
                OutlinedButton(onClick = onOpenChat) {
                    Icon(AragentIcons.AutoMirrored.Rounded.Chat, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(4.dp))
                    Text("Chat")
                }
                Spacer(Modifier.weight(1f))
                IconButton(onClick = onRefresh) {
                    Icon(Icons.Outlined.Refresh, contentDescription = "Refresh sessions")
                }
            }
        }
    }

    if (showRename) {
        AlertDialog(
            onDismissRequest = { showRename = false },
            title = { Text("Rename session") },
            text = {
                OutlinedTextField(
                    value = renameInput,
                    onValueChange = { renameInput = it },
                    singleLine = true,
                    label = { Text("Session name") },
                    modifier = Modifier.fillMaxWidth(),
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        val trimmed = renameInput.trim()
                        if (trimmed.isNotEmpty()) {
                            onRenameSession(trimmed)
                            showRename = false
                        }
                    },
                    enabled = renameInput.isNotBlank(),
                ) { Text("Rename") }
            },
            dismissButton = {
                TextButton(onClick = { showRename = false }) { Text("Cancel") }
            },
        )
    }

    if (showHandoff) {
        AlertDialog(
            onDismissRequest = { showHandoff = false },
            title = { Text("Handoff session") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = "Start a fresh session with a summary of this one.",
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    OutlinedTextField(
                        value = handoffInput,
                        onValueChange = { handoffInput = it },
                        label = { Text("Optional instructions") },
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        onHandoff(handoffInput.trim().takeIf { it.isNotEmpty() })
                        showHandoff = false
                    },
                ) { Text("Handoff") }
            },
            dismissButton = {
                TextButton(onClick = { showHandoff = false }) { Text("Cancel") }
            },
        )
    }

    if (showMove) {
        AlertDialog(
            onDismissRequest = { showMove = false },
            title = { Text("Move session to project") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = "Update the working directory recorded for this session.",
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    OutlinedTextField(
                        value = moveInput,
                        onValueChange = { moveInput = it },
                        label = { Text("Project directory") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        val target = moveInput.trim()
                        if (target.isNotEmpty()) {
                            onMoveSession(target)
                            showMove = false
                        }
                    },
                    enabled = moveInput.isNotBlank(),
                ) { Text("Move") }
            },
            dismissButton = {
                TextButton(onClick = { showMove = false }) { Text("Cancel") }
            },
        )
    }
}

@Composable
private fun StatChip(label: String) {
    Surface(
        color = MaterialTheme.colorScheme.secondaryContainer,
        contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
        shape = MaterialTheme.shapes.small,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
        )
    }
}

private fun formatSizeKb(sizeKb: Long): String =
    if (sizeKb >= 1024L) {
        "%.1f MB".format(Locale.getDefault(), sizeKb / 1024.0)
    } else {
        "$sizeKb KB"
    }

private fun formatTokens(tokens: Long): String = when {
    tokens >= 1_000_000L -> "%.1fM".format(Locale.getDefault(), tokens / 1_000_000.0)
    tokens >= 1_000L -> "%.1fk".format(Locale.getDefault(), tokens / 1_000.0)
    else -> tokens.toString()
}
