package dev.aragent.feature.sessions

import dev.aragent.core.ui.AragentIcons

import android.content.Intent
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
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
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
import androidx.compose.material.icons.outlined.Share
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
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import dev.aragent.core.ui.ActionRow
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentSpacingTokens
import dev.aragent.core.ui.EmptyStateCard
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.LoadingRow
import dev.aragent.core.ui.NoticeBanner
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.text.SimpleDateFormat
import java.io.File
import java.util.Date
import java.util.Locale

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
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
    val openDestinationError = stringResource(R.string.sessions_open_destination_failed)
    val zipExportLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.CreateDocument("application/zip"),
    ) { uri ->
        if (uri != null) {
            val resolver = context.applicationContext.contentResolver
            onExportZip { tempFile ->
                resolver.openOutputStream(uri)?.use { destination ->
                    tempFile.inputStream().use { source -> source.copyTo(destination) }
                    destination.flush()
                } ?: throw java.io.IOException(openDestinationError)
            }
        }
    }
    val scope = rememberCoroutineScope()
    var shareNotice by remember { mutableStateOf<String?>(null) }
    val shareArchiveTitle = stringResource(R.string.sessions_share_archive)
    val shareExportTitle = stringResource(R.string.sessions_share_export)
    val shareFailedMessage = stringResource(R.string.sessions_share_failed)

    /** Copies [source] into the FileProvider cache root and opens the system share sheet. */
    suspend fun shareFile(source: File, mimeType: String, chooserTitle: String) {
        val uri = withContext(Dispatchers.IO) {
            val shareDir = File(context.cacheDir, "share").apply { mkdirs() }
            val target = File(shareDir, source.name)
            source.copyTo(target, overwrite = true)
            FileProvider.getUriForFile(context, "${context.packageName}.files", target)
        }
        withContext(Dispatchers.Main.immediate) {
            val intent = Intent(Intent.ACTION_SEND).apply {
                type = mimeType
                putExtra(Intent.EXTRA_STREAM, uri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            context.startActivity(Intent.createChooser(intent, chooserTitle))
        }
    }

    val exportOwnedByCurrentSession = exportDependsOnSession(
        state.exportedHtmlSessionPath,
        state.sessionFile.orEmpty(),
    )
    val exportedHtml = remember(
        state.exportedHtmlPath,
        state.exportedHtmlSessionPath,
        state.sessionFile,
    ) {
        if (exportDependsOnSession(state.exportedHtmlSessionPath, state.sessionFile.orEmpty())) {
            state.exportedHtmlPath?.let(::File)?.takeIf { it.isFile }
        } else {
            null
        }
    }
    val shareZip: () -> Unit = {
        onExportZip { tempFile ->
            shareFile(tempFile, "application/zip", shareArchiveTitle)
        }
    }
    val shareHtml: (() -> Unit)? = exportedHtml?.let { file ->
        val action: () -> Unit = {
            scope.launch {
                runCatching { shareFile(file, "text/html", shareExportTitle) }
                    .onFailure { error ->
                        shareNotice = error.message ?: shareFailedMessage
                    }
            }
        }
        action
    }

    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (state.error != null || state.status != null || shareNotice != null) {
            stickyHeader(key = "banners", contentType = "banner") {
                Surface(color = MaterialTheme.colorScheme.background) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(vertical = 6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        state.error?.let { message ->
                            ErrorBannerCard(
                                errorText = message,
                                onDismiss = onDismissError,
                                actionLabel = stringResource(R.string.sessions_refresh),
                                onAction = onRefresh,
                            )
                        }
                        state.status?.let { message ->
                            NoticeBanner(text = message, onDismiss = onDismissStatus)
                        }
                        shareNotice?.let { message ->
                            NoticeBanner(
                                text = message,
                                onDismiss = { shareNotice = null },
                            )
                        }
                    }
                }
            }
        }

        item(key = "active-session", contentType = "active-session") {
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
                        sessionArchiveName(System.currentTimeMillis()),
                    )
                },
                onShareZip = shareZip,
                onShareHtml = shareHtml,
            )
        }

        item(key = "history-header", contentType = "header") {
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
                        text = stringResource(R.string.sessions_saved_count, visibleSessions.size),
                        style = MaterialTheme.typography.titleSmall,
                    )
                }
                if (showWorkspaceFilter) {
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        FilterChip(
                            selected = !filterCurrentWorkspace,
                            onClick = { onToggleWorkspaceFilter(false) },
                            label = { Text(stringResource(R.string.sessions_filter_all)) },
                        )
                        FilterChip(
                            selected = filterCurrentWorkspace,
                            onClick = { onToggleWorkspaceFilter(true) },
                            label = { Text(stringResource(R.string.sessions_filter_project)) },
                        )
                    }
                }
            }
        }

        item(key = "session-search", contentType = "search") {
            OutlinedTextField(
                value = state.searchQuery,
                onValueChange = onSearchQueryChange,
                modifier = Modifier.fillMaxWidth(),
                singleLine = true,
                label = { Text(stringResource(R.string.sessions_search)) },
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
                                contentDescription = stringResource(R.string.sessions_clear_search),
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                },
            )
        }

        if (state.loadingSessions && state.sessions.isEmpty()) {
            item(key = "sessions-loading", contentType = "loading") {
                LoadingRow(label = stringResource(R.string.sessions_loading))
            }
        } else if (visibleSessions.isEmpty()) {
            item(key = "sessions-empty", contentType = "empty") {
                EmptyStateCard(
                    icon = AragentIcons.Outlined.History,
                    title = stringResource(
                        if (filterCurrentWorkspace && state.sessions.isNotEmpty()) {
                            R.string.sessions_empty_project_title
                        } else {
                            R.string.sessions_empty_title
                        },
                    ),
                    subtitle = stringResource(
                        if (filterCurrentWorkspace && state.sessions.isNotEmpty()) {
                            R.string.sessions_empty_project_subtitle
                        } else {
                            R.string.sessions_empty_subtitle
                        },
                    ),
                    actionLabel = stringResource(
                        if (filterCurrentWorkspace && state.sessions.isNotEmpty()) {
                            R.string.sessions_show_all
                        } else {
                            R.string.sessions_open_chat
                        },
                    ),
                    onAction = if (filterCurrentWorkspace && state.sessions.isNotEmpty()) {
                        { onToggleWorkspaceFilter(false) }
                    } else {
                        onOpenChat
                    },
                )
            }
        } else {
            items(
                items = visibleSessions,
                key = { it.path },
                contentType = { "session-row" },
            ) { session ->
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
                                if (session.corrupt) {
                                    StatusPill(
                                        label = stringResource(R.string.sessions_corrupt),
                                        tone = StatusTone.Error,
                                    )
                                }
                                if (pinned) {
                                    StatusPill(
                                        label = stringResource(R.string.sessions_pinned),
                                        tone = StatusTone.Info,
                                    )
                                }
                                if (isCurrent) {
                                    StatusPill(
                                        label = stringResource(R.string.sessions_active),
                                        tone = StatusTone.Success,
                                    )
                                } else if (isSelected) {
                                    StatusPill(
                                        label = stringResource(R.string.sessions_selected),
                                        tone = StatusTone.Neutral,
                                    )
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

        item(key = "advanced-section", contentType = "advanced") {
            Surface(
                color = MaterialTheme.colorScheme.surfaceContainerLow,
                shape = MaterialTheme.shapes.medium,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(modifier = Modifier.padding(14.dp)) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = AragentDimensTokens.touchTarget)
                            .clickable(role = Role.Button) { showAdvanced = !showAdvanced },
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
                            Text(
                                stringResource(R.string.sessions_advanced_controls),
                                style = MaterialTheme.typography.titleSmall,
                            )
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
                                    label = { Text(stringResource(R.string.sessions_session_file_path)) },
                                    singleLine = true,
                                )
                                FilledTonalButton(
                                    onClick = { onSwitchSession(pathInput) },
                                    enabled = pathInput.isNotBlank(),
                                ) { Text(stringResource(R.string.sessions_switch)) }
                            }
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween,
                            ) {
                                Text(
                                    text = stringResource(
                                        R.string.sessions_branch_points_count,
                                        state.branchPoints.size,
                                    ),
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                IconButton(
                                    onClick = onRefresh,
                                    modifier = Modifier
                                        .size(AragentDimensTokens.touchTarget)
                                        .semantics { role = Role.Button },
                                ) {
                                    Icon(
                                        imageVector = Icons.Outlined.Refresh,
                                        contentDescription = stringResource(R.string.sessions_refresh_branch_points),
                                        modifier = Modifier.size(16.dp),
                                    )
                                }
                            }
                            when {
                                state.loadingBranchPoints -> Text(
                                    text = stringResource(R.string.sessions_loading_branch_points),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                state.branchPoints.isEmpty() -> Text(
                                    text = stringResource(R.string.sessions_no_branch_points),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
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
                                    label = { Text(stringResource(R.string.sessions_branch_entry_id)) },
                                    singleLine = true,
                                )
                                FilledTonalButton(
                                    onClick = { onBranch(branchInput) },
                                    enabled = branchInput.isNotBlank(),
                                ) { Text(stringResource(R.string.sessions_branch)) }
                            }
                        }
                    }
                }
            }
        }

        if (showAdvanced && !state.loadingBranchPoints) {
            items(
                items = state.branchPoints,
                key = { "branch-${it.entryId}" },
                contentType = { "branch-row" },
            ) { point ->
                BranchPointRow(point = point, onBranch = onBranch)
            }
        }
    }

    deleteTarget?.let { session ->
        val name = session.name.ifBlank {
            session.path.substringAfterLast('/').removeSuffix(".jsonl")
        }
        AlertDialog(
            onDismissRequest = { deleteTarget = null },
            title = { Text(stringResource(R.string.sessions_delete_title)) },
            text = {
                Text(
                    stringResource(
                        R.string.sessions_delete_message,
                        name,
                        formatSizeKb(session.sizeKb),
                    ),
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        deleteTarget = null
                        onDeleteSession(session.path)
                    },
                ) { Text(stringResource(R.string.sessions_delete)) }
            },
            dismissButton = {
                TextButton(onClick = { deleteTarget = null }) {
                    Text(stringResource(R.string.sessions_cancel))
                }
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
                    .verticalScroll(rememberScrollState())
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
                ActionRow(
                    icon = Icons.Outlined.PlayArrow,
                    label = stringResource(R.string.sessions_resume),
                    onClick = {
                        actionTarget = null
                        onSwitchSession(session.path)
                    },
                )
                ActionRow(
                    icon = AragentIcons.Outlined.CallSplit,
                    label = stringResource(R.string.sessions_fork),
                    onClick = {
                        actionTarget = null
                        onSelectSession(session.path)
                        onForkSelected()
                    },
                )
                ActionRow(
                    icon = Icons.Outlined.Edit,
                    label = stringResource(R.string.sessions_rename),
                    enabled = isCurrent,
                    onClick = {
                        actionTarget = null
                        renameInput = session.name
                        renameTarget = session
                    },
                )
                ActionRow(
                    icon = Icons.Outlined.Star,
                    label = stringResource(
                        if (pinned) R.string.sessions_unpin else R.string.sessions_pin,
                    ),
                    onClick = {
                        actionTarget = null
                        onTogglePin(session.path)
                    },
                )
                ActionRow(
                    icon = AragentIcons.Outlined.Folder,
                    label = stringResource(R.string.sessions_move_project),
                    enabled = isCurrent,
                    onClick = {
                        actionTarget = null
                        actionMoveInput = session.cwd ?: session.path.substringBeforeLast('/')
                        actionMoveTarget = session
                    },
                )
                ActionRow(
                    icon = AragentIcons.AutoMirrored.Outlined.OpenInNew,
                    label = stringResource(R.string.sessions_export_html),
                    enabled = isCurrent,
                    onClick = {
                        actionTarget = null
                        onExportHtml()
                    },
                )
                ActionRow(
                    icon = AragentIcons.Outlined.FileUpload,
                    label = stringResource(R.string.sessions_export_zip),
                    enabled = isCurrent,
                    onClick = {
                        actionTarget = null
                        zipExportLauncher.launch(
                            sessionArchiveName(System.currentTimeMillis()),
                        )
                    },
                )
                ActionRow(
                    icon = Icons.Outlined.Share,
                    label = stringResource(R.string.sessions_share_zip),
                    enabled = isCurrent && !state.exportingZip,
                    onClick = {
                        actionTarget = null
                        shareZip()
                    },
                )
                if (shareHtml != null && exportOwnedByCurrentSession) {
                    ActionRow(
                        icon = Icons.Outlined.Share,
                        label = stringResource(R.string.sessions_share_html),
                        enabled = isCurrent && exportOwnedByCurrentSession,
                        onClick = {
                            actionTarget = null
                            shareHtml()
                        },
                    )
                }
                ActionRow(
                    icon = Icons.Outlined.Delete,
                    label = stringResource(R.string.sessions_delete),
                    destructive = true,
                    onClick = {
                        actionTarget = null
                        deleteTarget = session
                    },
                )
            }
        }
    }

    renameTarget?.let { session ->
        AlertDialog(
            onDismissRequest = { renameTarget = null },
            title = { Text(stringResource(R.string.sessions_rename_title)) },
            text = {
                OutlinedTextField(
                    value = renameInput,
                    onValueChange = { renameInput = it },
                    singleLine = true,
                    label = { Text(stringResource(R.string.sessions_session_name)) },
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
                ) { Text(stringResource(R.string.sessions_rename)) }
            },
            dismissButton = {
                TextButton(onClick = { renameTarget = null }) {
                    Text(stringResource(R.string.sessions_cancel))
                }
            },
        )
    }

    actionMoveTarget?.let {
        AlertDialog(
            onDismissRequest = { actionMoveTarget = null },
            title = { Text(stringResource(R.string.sessions_move_title)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = stringResource(R.string.sessions_move_description),
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    OutlinedTextField(
                        value = actionMoveInput,
                        onValueChange = { actionMoveInput = it },
                        label = { Text(stringResource(R.string.sessions_project_directory)) },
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
                ) { Text(stringResource(R.string.sessions_move)) }
            },
            dismissButton = {
                TextButton(onClick = { actionMoveTarget = null }) {
                    Text(stringResource(R.string.sessions_cancel))
                }
            },
        )
    }
}

@Composable
private fun BranchPointRow(
    point: BranchPoint,
    onBranch: (String) -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = AragentDimensTokens.touchTarget)
            .clickable(role = Role.Button) { onBranch(point.entryId) },
    ) {
        Row(
            modifier = Modifier.padding(AragentSpacingTokens.sm),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
        ) {
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xxs),
            ) {
                Text(
                    text = point.text
                        .replace('\n', ' ')
                        .trim()
                        .ifBlank { stringResource(R.string.sessions_empty_message) },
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
    onShareZip: () -> Unit = {},
    onShareHtml: (() -> Unit)? = null,
) {
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val exportOwnedByCurrentSession = exportDependsOnSession(
        state.exportedHtmlSessionPath,
        state.sessionFile.orEmpty(),
    )
    val shareHtmlAction = if (exportOwnedByCurrentSession) onShareHtml else null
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
                        text = state.sessionName?.takeIf { it.isNotBlank() }
                            ?: stringResource(R.string.sessions_current_session),
                        style = MaterialTheme.typography.titleMedium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = state.sessionId ?: stringResource(R.string.sessions_not_started),
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    StatusPill(
                        label = stringResource(
                            if (state.streaming) R.string.sessions_streaming else R.string.sessions_active,
                        ),
                        tone = if (state.streaming) StatusTone.Info else StatusTone.Success,
                        loading = state.streaming,
                    )
                    Box {
                        IconButton(
                            onClick = { showActions = true },
                            modifier = Modifier
                                .size(AragentDimensTokens.touchTarget)
                                .semantics { role = Role.Button },
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.MoreVert,
                                contentDescription = stringResource(R.string.sessions_actions),
                            )
                        }
                        DropdownMenu(
                            expanded = showActions,
                            onDismissRequest = { showActions = false },
                        ) {
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.sessions_rename)) },
                                onClick = {
                                    showActions = false
                                    renameInput = state.sessionName.orEmpty()
                                    showRename = true
                                },
                            )
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.sessions_fork)) },
                                onClick = {
                                    showActions = false
                                    onForkSelected()
                                },
                                enabled = state.selectedSessionPath != null,
                            )
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.sessions_compact)) },
                                onClick = {
                                    showActions = false
                                    onCompactSession()
                                },
                                enabled = !state.streaming,
                            )
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.sessions_handoff)) },
                                onClick = {
                                    showActions = false
                                    handoffInput = ""
                                    showHandoff = true
                                },
                                enabled = !state.streaming,
                            )
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.sessions_move_project)) },
                                onClick = {
                                    showActions = false
                                    moveInput = state.sessionFile?.substringBeforeLast('/').orEmpty()
                                    showMove = true
                                },
                                enabled = !state.sessionId.isNullOrBlank(),
                            )
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.sessions_export_html)) },
                                onClick = {
                                    showActions = false
                                    onExportHtml()
                                },
                            )
                            DropdownMenuItem(
                                text = {
                                    Text(
                                        stringResource(
                                            if (state.exportingZip) R.string.sessions_exporting
                                            else R.string.sessions_export_zip,
                                        ),
                                    )
                                },
                                onClick = {
                                    showActions = false
                                    onExportZip()
                                },
                                enabled = !state.sessionId.isNullOrBlank() && !state.exportingZip,
                            )
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.sessions_share_zip)) },
                                onClick = {
                                    showActions = false
                                    onShareZip()
                                },
                                enabled = !state.sessionId.isNullOrBlank() && !state.exportingZip,
                            )
                            if (shareHtmlAction != null) {
                                DropdownMenuItem(
                                    text = { Text(stringResource(R.string.sessions_share_html)) },
                                    onClick = {
                                        showActions = false
                                        shareHtmlAction()
                                    },
                                )
                            }
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.sessions_copy_path)) },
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
                                text = { Text(stringResource(R.string.sessions_refresh)) },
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
                text = stringResource(R.string.sessions_stats),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                if (state.contextTokens > 0L || state.contextWindow > 0L) {
                    item(key = "context", contentType = "stat") {
                        StatChip(
                            stringResource(
                                R.string.sessions_stat_context,
                                formatTokens(state.contextTokens),
                                formatTokens(state.contextWindow),
                            ),
                        )
                    }
                }
                state.thinkingLevel?.let { level ->
                    item(key = "thinking", contentType = "stat") {
                        StatChip(stringResource(R.string.sessions_stat_thinking, level))
                    }
                }
                item(key = "messages", contentType = "stat") {
                    StatChip(
                        pluralStringResource(
                            R.plurals.sessions_stat_messages,
                            state.messageCount,
                            state.messageCount,
                        ),
                    )
                }
                item(key = "auto-compact", contentType = "stat") {
                    StatChip(
                        stringResource(
                            R.string.sessions_stat_auto_compact,
                            stringResource(
                                if (state.autoCompaction) R.string.sessions_on
                                else R.string.sessions_off,
                            ),
                        ),
                    )
                }
                if (state.fastModeEnabled) {
                    item(key = "fast-mode", contentType = "stat") {
                        StatChip(stringResource(R.string.sessions_stat_fast_mode))
                    }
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
                        Text(
                            stringResource(
                                if (copiedPath) R.string.sessions_copied_path
                                else R.string.sessions_copy_path,
                            ),
                        )
                    }
                }
            }

            state.exportedHtmlPath?.let { exported ->
                Text(
                    text = stringResource(
                        R.string.sessions_exported,
                        exported.substringAfterLast('/'),
                    ),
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
                    Text(stringResource(R.string.sessions_new))
                }
                OutlinedButton(onClick = onOpenChat) {
                    Icon(AragentIcons.AutoMirrored.Rounded.Chat, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(4.dp))
                    Text(stringResource(R.string.sessions_chat))
                }
                Spacer(Modifier.weight(1f))
                IconButton(onClick = onRefresh) {
                    Icon(
                        Icons.Outlined.Refresh,
                        contentDescription = stringResource(R.string.sessions_refresh_sessions),
                    )
                }
            }
        }
    }

    if (showRename) {
        AlertDialog(
            onDismissRequest = { showRename = false },
            title = { Text(stringResource(R.string.sessions_rename_title)) },
            text = {
                OutlinedTextField(
                    value = renameInput,
                    onValueChange = { renameInput = it },
                    singleLine = true,
                    label = { Text(stringResource(R.string.sessions_session_name)) },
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
                ) { Text(stringResource(R.string.sessions_rename)) }
            },
            dismissButton = {
                TextButton(onClick = { showRename = false }) {
                    Text(stringResource(R.string.sessions_cancel))
                }
            },
        )
    }

    if (showHandoff) {
        AlertDialog(
            onDismissRequest = { showHandoff = false },
            title = { Text(stringResource(R.string.sessions_handoff_title)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = stringResource(R.string.sessions_handoff_description),
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    OutlinedTextField(
                        value = handoffInput,
                        onValueChange = { handoffInput = it },
                        label = { Text(stringResource(R.string.sessions_handoff_instructions)) },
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
                ) { Text(stringResource(R.string.sessions_handoff)) }
            },
            dismissButton = {
                TextButton(onClick = { showHandoff = false }) {
                    Text(stringResource(R.string.sessions_cancel))
                }
            },
        )
    }

    if (showMove) {
        AlertDialog(
            onDismissRequest = { showMove = false },
            title = { Text(stringResource(R.string.sessions_move_title)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = stringResource(R.string.sessions_move_description),
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    OutlinedTextField(
                        value = moveInput,
                        onValueChange = { moveInput = it },
                        label = { Text(stringResource(R.string.sessions_project_directory)) },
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
                ) { Text(stringResource(R.string.sessions_move)) }
            },
            dismissButton = {
                TextButton(onClick = { showMove = false }) {
                    Text(stringResource(R.string.sessions_cancel))
                }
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
