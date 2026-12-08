package dev.aragent.feature.projects

import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.Chat
import androidx.compose.material.icons.outlined.AccountTree
import androidx.compose.material.icons.outlined.ChevronRight
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.CreateNewFolder
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.FileUpload
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.FolderOpen
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.CodeBlockCard
import dev.aragent.core.ui.EmptyStateCard
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.NoticeBanner
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone
import java.io.File

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ProjectsScreen(
    state: ProjectUiState,
    activeWorkspace: File?,
    onImport: (Uri, String) -> Unit,
    onSelect: (File) -> Unit,
    onOpenFile: (String) -> Unit,
    onClearPreview: () -> Unit,
    onExport: (Uri) -> Unit,
    onRefresh: () -> Unit,
    onOpenChat: () -> Unit,
    onDismissError: () -> Unit,
    onDismissStatus: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var showImportDialog by rememberSaveable { mutableStateOf(false) }
    var pendingProjectName by rememberSaveable { mutableStateOf("") }
    var fileQuery by rememberSaveable(state.selected?.absolutePath) { mutableStateOf("") }
    var viewingFilesOnCompact by rememberSaveable { mutableStateOf(false) }

    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) {
            onImport(uri, pendingProjectName.ifBlank { "imported-project" })
            pendingProjectName = ""
        }
    }
    val exporter = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) onExport(uri)
    }
    val filteredFiles = remember(state.files, fileQuery) {
        val q = fileQuery.trim()
        if (q.isEmpty()) state.files else state.files.filter { it.contains(q, ignoreCase = true) }
    }

    Column(modifier = modifier.fillMaxSize()) {
        if (state.busy) {
            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
        }

        state.status?.let { message ->
            NoticeBanner(
                text = message,
                onDismiss = onDismissStatus,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            )
        }

        state.error?.let { message ->
            ErrorBannerCard(
                errorText = message,
                onDismiss = onDismissError,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            )
        }

        BoxWithConstraints(modifier = Modifier.weight(1f).fillMaxWidth()) {
            val expanded = maxWidth >= 600.dp
            if (expanded) {
                Row(modifier = Modifier.fillMaxSize()) {
                    ProjectListPane(
                        projects = state.projects,
                        selected = state.selected,
                        activeWorkspace = activeWorkspace,
                        busy = state.busy,
                        onSelect = onSelect,
                        onOpenImport = { showImportDialog = true },
                        onRefresh = onRefresh,
                        onOpenChat = onOpenChat,
                        modifier = Modifier.weight(1f).fillMaxHeight(),
                    )
                    HorizontalDivider(modifier = Modifier.width(1.dp).fillMaxHeight())
                    ProjectFilesPane(
                        project = state.selected,
                        branch = state.branch,
                        files = filteredFiles,
                        totalFiles = state.files.size,
                        query = fileQuery,
                        onQueryChange = { fileQuery = it },
                        onOpenFile = onOpenFile,
                        onBack = null,
                        onOpenChat = onOpenChat,
                        modifier = Modifier.weight(1.2f).fillMaxHeight(),
                    )
                    if (state.preview.isNotEmpty()) {
                        HorizontalDivider(modifier = Modifier.width(1.dp).fillMaxHeight())
                        FilePreviewPane(
                            fileName = state.selectedFile ?: "Preview",
                            content = state.preview,
                            onExport = { exporter.launch(null) },
                            onClose = onClearPreview,
                            modifier = Modifier.weight(1.4f).fillMaxHeight(),
                        )
                    }
                }
            } else {
                val showDetail = viewingFilesOnCompact && state.selected != null
                BackHandler(enabled = showDetail) {
                    viewingFilesOnCompact = false
                }
                AnimatedContent(
                    targetState = showDetail,
                    label = "projects-pane",
                    modifier = Modifier.fillMaxSize(),
                ) { detail ->
                    if (detail) {
                        ProjectFilesPane(
                            project = state.selected,
                            branch = state.branch,
                            files = filteredFiles,
                            totalFiles = state.files.size,
                            query = fileQuery,
                            onQueryChange = { fileQuery = it },
                            onOpenFile = onOpenFile,
                            onBack = { viewingFilesOnCompact = false },
                            onOpenChat = onOpenChat,
                            modifier = Modifier.fillMaxSize(),
                        )
                    } else {
                        ProjectListPane(
                            projects = state.projects,
                            selected = state.selected,
                            activeWorkspace = activeWorkspace,
                            busy = state.busy,
                            onSelect = { project ->
                                onSelect(project)
                                viewingFilesOnCompact = true
                            },
                            onOpenImport = { showImportDialog = true },
                            onRefresh = onRefresh,
                            onOpenChat = onOpenChat,
                            modifier = Modifier.fillMaxSize(),
                        )
                    }
                }

                if (state.preview.isNotEmpty()) {
                    ModalBottomSheet(onDismissRequest = onClearPreview) {
                        FilePreviewPane(
                            fileName = state.selectedFile ?: "Preview",
                            content = state.preview,
                            onExport = { exporter.launch(null) },
                            onClose = onClearPreview,
                            modifier = Modifier.fillMaxWidth().padding(bottom = 24.dp),
                        )
                    }
                }
            }
        }
    }

    if (showImportDialog) {
        AlertDialog(
            onDismissRequest = { showImportDialog = false },
            title = { Text("Import SAF folder") },
            text = {
                OutlinedTextField(
                    value = pendingProjectName,
                    onValueChange = { pendingProjectName = it },
                    label = { Text("Project name") },
                    placeholder = { Text("my-app") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
            },
            confirmButton = {
                Button(
                    onClick = {
                        showImportDialog = false
                        picker.launch(null)
                    },
                    enabled = pendingProjectName.isNotBlank(),
                ) {
                    Text("Choose folder")
                }
            },
            dismissButton = {
                TextButton(onClick = { showImportDialog = false }) { Text("Cancel") }
            },
        )
    }
}

@Composable
private fun ProjectListPane(
    projects: List<File>,
    selected: File?,
    activeWorkspace: File?,
    busy: Boolean,
    onSelect: (File) -> Unit,
    onOpenImport: () -> Unit,
    onRefresh: () -> Unit,
    onOpenChat: () -> Unit,
    modifier: Modifier = Modifier,
) {
    LazyColumn(
        modifier = modifier,
        contentPadding = PaddingValues(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        item {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Button(
                    onClick = onOpenImport,
                    enabled = !busy,
                    modifier = Modifier.weight(1f),
                ) {
                    Icon(Icons.Outlined.CreateNewFolder, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Import folder")
                }
                IconButton(onClick = onRefresh) {
                    Icon(Icons.Outlined.Refresh, contentDescription = "Refresh projects")
                }
            }
        }

        if (projects.isEmpty()) {
            item {
                EmptyStateCard(
                    icon = Icons.Outlined.FolderOpen,
                    title = "No workspaces yet",
                    subtitle = "Import a folder via Storage Access Framework or start chatting in the default workspace.",
                    actionLabel = "Import folder",
                    onAction = onOpenImport,
                )
            }
        } else {
            items(projects, key = { it.absolutePath }) { project ->
                val isActive = activeWorkspace?.absolutePath == project.absolutePath
                val isSelected = selected?.absolutePath == project.absolutePath
                Surface(
                    color = if (isActive || isSelected) {
                        MaterialTheme.colorScheme.secondaryContainer
                    } else {
                        MaterialTheme.colorScheme.surfaceContainerLow
                    },
                    shape = MaterialTheme.shapes.medium,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onSelect(project) },
                ) {
                    ListItem(
                        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                        leadingContent = {
                            Icon(
                                imageVector = if (isActive) Icons.Outlined.FolderOpen else Icons.Outlined.Folder,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.primary,
                            )
                        },
                        headlineContent = {
                            Text(
                                text = project.name,
                                style = MaterialTheme.typography.titleSmall,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        },
                        supportingContent = {
                            if (isActive) {
                                StatusPill(label = "Active in Chat", tone = StatusTone.Success)
                            } else {
                                Text(
                                    text = "Tap to browse & switch",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        },
                        trailingContent = {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                if (isActive) {
                                    IconButton(onClick = onOpenChat) {
                                        Icon(
                                            imageVector = Icons.AutoMirrored.Rounded.Chat,
                                            contentDescription = "Open Chat",
                                        )
                                    }
                                }
                                Icon(
                                    imageVector = Icons.Outlined.ChevronRight,
                                    contentDescription = "Browse files",
                                )
                            }
                        },
                    )
                }
            }
        }
    }
}

@Composable
private fun ProjectFilesPane(
    project: File?,
    branch: String?,
    files: List<String>,
    totalFiles: Int,
    query: String,
    onQueryChange: (String) -> Unit,
    onOpenFile: (String) -> Unit,
    onBack: (() -> Unit)?,
    onOpenChat: () -> Unit,
    modifier: Modifier = Modifier,
) {
    if (project == null) {
        Box(modifier = modifier.padding(16.dp), contentAlignment = Alignment.Center) {
            EmptyStateCard(
                icon = Icons.Outlined.Folder,
                title = "Select a project",
                subtitle = "Choose a workspace from the list to inspect its git branch and files.",
            )
        }
        return
    }

    Column(modifier = modifier) {
        Surface(color = MaterialTheme.colorScheme.surfaceContainer) {
            Column(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (onBack != null) {
                        IconButton(onClick = onBack, modifier = Modifier.size(32.dp)) {
                            Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back to projects")
                        }
                    }
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = project.name,
                            style = MaterialTheme.typography.titleMedium,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            text = "$totalFiles files",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    StatusPill(
                        label = branch ?: "no git",
                        tone = if (branch != null) StatusTone.Info else StatusTone.Neutral,
                        leadingDot = false,
                    )
                    FilledTonalButton(onClick = onOpenChat) {
                        Text("Chat")
                    }
                }

                OutlinedTextField(
                    value = query,
                    onValueChange = onQueryChange,
                    placeholder = { Text("Filter files…") },
                    leadingIcon = { Icon(Icons.Outlined.Search, contentDescription = null) },
                    trailingIcon = if (query.isNotEmpty()) {
                        {
                            IconButton(onClick = { onQueryChange("") }) {
                                Icon(Icons.Outlined.Close, contentDescription = "Clear filter")
                            }
                        }
                    } else {
                        null
                    },
                    singleLine = true,
                    shape = MaterialTheme.shapes.medium,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }

        if (files.isEmpty()) {
            Box(modifier = Modifier.fillMaxSize().padding(16.dp), contentAlignment = Alignment.Center) {
                EmptyStateCard(
                    icon = Icons.Outlined.AccountTree,
                    title = if (totalFiles == 0) "Empty workspace" else "No matching files",
                    subtitle = if (totalFiles == 0) "No files found in ${project.name}." else "Try a different filter.",
                )
            }
        } else {
            LazyColumn(
                modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(12.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                items(files, key = { it }) { path ->
                    val isCode = path.substringAfterLast('.', "") in setOf(
                        "kt", "kts", "rs", "go", "ts", "js", "py", "c", "h", "toml", "yaml", "yml", "json",
                    )
                    Surface(
                        color = MaterialTheme.colorScheme.surfaceContainerLow,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onOpenFile(path) },
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(
                                imageVector = if (isCode) Icons.Outlined.Code else Icons.Outlined.Description,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.primary,
                                modifier = Modifier.size(18.dp),
                            )
                            Text(
                                text = path,
                                fontFamily = FontFamily.Monospace,
                                style = MaterialTheme.typography.bodySmall,
                                maxLines = 2,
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

@Composable
private fun FilePreviewPane(
    fileName: String,
    content: String,
    onExport: () -> Unit,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Column(
        modifier = modifier.padding(horizontal = 12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = fileName,
                style = MaterialTheme.typography.titleSmall,
                fontFamily = FontFamily.Monospace,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                TextButton(onClick = onExport) {
                    Icon(Icons.Outlined.FileUpload, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(4.dp))
                    Text("Export")
                }
                IconButton(onClick = onClose) {
                    Icon(Icons.Outlined.Close, contentDescription = "Close preview")
                }
            }
        }
        Column(modifier = Modifier.verticalScroll(rememberScrollState())) {
            CodeBlockCard(
                code = content,
                language = fileName.substringAfterLast('.', "text"),
            )
        }
    }
}
