package dev.aragent.feature.projects

import dev.aragent.core.ui.AragentIcons

import android.Manifest
import android.content.pm.PackageManager
import android.content.Intent
import android.os.Environment
import android.provider.Settings
import android.os.Build
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.core.content.ContextCompat
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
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
import androidx.compose.material.icons.outlined.Close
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
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentSpacingTokens
import dev.aragent.core.ui.CodeBlockCard
import dev.aragent.core.ui.EmptyStateCard
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.ErrorStateCard
import dev.aragent.core.ui.LoadingRow
import dev.aragent.core.ui.NoticeBanner
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone
import java.io.File

private enum class ProjectsPane { List, Files, Preview }

@Composable
private fun PaneDivider() {
    HorizontalDivider(
        modifier = Modifier
            .width(AragentSpacingTokens.hairline)
            .fillMaxHeight(),
    )
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun ProjectsScreen(
    state: ProjectUiState,
    activeWorkspace: File?,
    onImport: (Uri, String) -> Unit,
    onCreateWorkspace: (String) -> Unit,
    onOpenLocalPath: (String) -> Unit,
    onSelect: (File) -> Unit,
    onOpenFile: (String) -> Unit,
    onClearPreview: () -> Unit,
    onExport: (Uri) -> Unit,
    onRefresh: () -> Unit,
    onOpenChat: () -> Unit,
    onDismissError: () -> Unit,
    onDismissStatus: () -> Unit,
    onAskAboutPath: (String) -> Unit = {},
    modifier: Modifier = Modifier,
) {
    var actionProject by remember { mutableStateOf<File?>(null) }
    var actionFile by remember { mutableStateOf<String?>(null) }
    var showImportDialog by rememberSaveable { mutableStateOf(false) }
    var showLocalDialog by rememberSaveable { mutableStateOf(false) }
    var localIsNew by rememberSaveable { mutableStateOf(true) }
    var pendingProjectName by rememberSaveable { mutableStateOf("") }
    var pendingLocalInput by rememberSaveable { mutableStateOf("") }
    var pendingPermissionPath by rememberSaveable { mutableStateOf<String?>(null) }
    var fileQuery by rememberSaveable(state.selected?.absolutePath) { mutableStateOf("") }
    var viewingFilesOnCompact by rememberSaveable { mutableStateOf(false) }
    val context = LocalContext.current
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current

    val defaultImportName = stringResource(R.string.projects_default_import_name)
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) {
            onImport(uri, pendingProjectName.ifBlank { defaultImportName })
            pendingProjectName = ""
        }
    }
    val exporter = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) onExport(uri)
    }
    val storagePermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions(),
    ) { granted ->
        val path = pendingPermissionPath
        pendingPermissionPath = null
        if (path != null) {
            onOpenLocalPath(path)
        }
    }
    val filteredFiles = remember(state.files, fileQuery) {
        filterFilePaths(state.files, fileQuery)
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
            val layout = projectsPaneLayout(
                widthDp = maxWidth.value,
                mediumBreakpointDp = AragentDimensTokens.mediumBreakpoint.value,
                expandedBreakpointDp = AragentDimensTokens.expandedBreakpoint.value,
            )
            val previewOpen = state.selectedFile != null
            val onRetryPreview: () -> Unit = { state.selectedFile?.let(onOpenFile) }

            if (layout == ProjectsPaneLayout.Single) {
                val showFiles = viewingFilesOnCompact && state.selected != null
                val pane = when {
                    previewOpen -> ProjectsPane.Preview
                    showFiles -> ProjectsPane.Files
                    else -> ProjectsPane.List
                }
                BackHandler(enabled = previewOpen) { onClearPreview() }
                BackHandler(enabled = !previewOpen && showFiles) {
                    viewingFilesOnCompact = false
                }
                AnimatedContent(
                    targetState = pane,
                    label = "projects-pane",
                    modifier = Modifier.fillMaxSize(),
                ) { target ->
                    when (target) {
                        ProjectsPane.Preview -> FilePreviewPane(
                            fileName = state.selectedFile ?: stringResource(R.string.projects_preview_fallback_name),
                            content = state.preview,
                            loading = state.previewLoading,
                            error = state.previewError,
                            onRetry = onRetryPreview,
                            onExport = { exporter.launch(null) },
                            onClose = onClearPreview,
                            modifier = Modifier.fillMaxSize(),
                        )
                        ProjectsPane.Files -> ProjectFilesPane(
                            project = state.selected,
                            branch = state.branch,
                            files = filteredFiles,
                            totalFiles = state.files.size,
                            query = fileQuery,
                            onQueryChange = { fileQuery = it },
                            onOpenFile = onOpenFile,
                            onBack = { viewingFilesOnCompact = false },
                            onOpenChat = onOpenChat,
                            onLongPressFile = { actionFile = it },
                            modifier = Modifier.fillMaxSize(),
                        )
                        ProjectsPane.List -> ProjectListPane(
                            projects = state.projects,
                            selected = state.selected,
                            activeWorkspace = activeWorkspace,
                            busy = state.busy,
                            onSelect = { project ->
                                onSelect(project)
                                viewingFilesOnCompact = true
                            },
                            onOpenImport = { showImportDialog = true },
                            onOpenLocal = { showLocalDialog = true },
                            onRefresh = onRefresh,
                            onOpenChat = onOpenChat,
                            onLongPressProject = { actionProject = it },
                            modifier = Modifier.fillMaxSize(),
                        )
                    }
                }
            } else {
                BackHandler(enabled = previewOpen) { onClearPreview() }
                Row(modifier = Modifier.fillMaxSize()) {
                    ProjectListPane(
                        projects = state.projects,
                        selected = state.selected,
                        activeWorkspace = activeWorkspace,
                        busy = state.busy,
                        onSelect = onSelect,
                        onOpenImport = { showImportDialog = true },
                        onOpenLocal = { showLocalDialog = true },
                        onRefresh = onRefresh,
                        onOpenChat = onOpenChat,
                        onLongPressProject = { actionProject = it },
                        modifier = Modifier.weight(1f).fillMaxHeight(),
                    )
                    PaneDivider()
                    if (layout == ProjectsPaneLayout.ListDetailAndExtra) {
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
                            onLongPressFile = { actionFile = it },
                            modifier = Modifier.weight(1.2f).fillMaxHeight(),
                        )
                        if (previewOpen) {
                            PaneDivider()
                            FilePreviewPane(
                                fileName = state.selectedFile ?: stringResource(R.string.projects_preview_fallback_name),
                                content = state.preview,
                                loading = state.previewLoading,
                                error = state.previewError,
                                onRetry = onRetryPreview,
                                onExport = { exporter.launch(null) },
                                onClose = onClearPreview,
                                modifier = Modifier.weight(1.4f).fillMaxHeight(),
                            )
                        }
                    } else {
                        AnimatedContent(
                            targetState = previewOpen,
                            label = "projects-detail",
                            modifier = Modifier.weight(1.4f).fillMaxHeight(),
                        ) { preview ->
                            if (preview) {
                                FilePreviewPane(
                                    fileName = state.selectedFile ?: stringResource(R.string.projects_preview_fallback_name),
                                    content = state.preview,
                                    loading = state.previewLoading,
                                    error = state.previewError,
                                    onRetry = onRetryPreview,
                                    onExport = { exporter.launch(null) },
                                    onClose = onClearPreview,
                                    modifier = Modifier.fillMaxSize(),
                                )
                            } else {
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
                                    onLongPressFile = { actionFile = it },
                                    modifier = Modifier.fillMaxSize(),
                                )
                            }
                        }
                    }
                }
            }
        }
    }

    actionProject?.let { project ->
        ModalBottomSheet(onDismissRequest = { actionProject = null }) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp)
                    .padding(bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(project.name, style = MaterialTheme.typography.titleSmall, maxLines = 1)
                Text(
                    text = project.absolutePath,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                HorizontalDivider(modifier = Modifier.padding(vertical = 6.dp))
                TextButton(
                    onClick = {
                        actionProject = null
                        clipboard.setText(AnnotatedString(project.absolutePath))
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) { Text(stringResource(R.string.projects_copy_path), modifier = Modifier.fillMaxWidth()) }
                TextButton(
                    onClick = {
                        actionProject = null
                        onAskAboutPath(project.absolutePath)
                        onOpenChat()
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) { Text(stringResource(R.string.projects_ask_agent), modifier = Modifier.fillMaxWidth()) }
            }
        }
    }

    actionFile?.let { path ->
        val project = state.selected
        val absolute = project?.resolve(path)?.absolutePath ?: path
        ModalBottomSheet(onDismissRequest = { actionFile = null }) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp)
                    .padding(bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = path,
                    style = MaterialTheme.typography.titleSmall,
                    fontFamily = FontFamily.Monospace,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                HorizontalDivider(modifier = Modifier.padding(vertical = 6.dp))
                TextButton(
                    onClick = {
                        actionFile = null
                        onOpenFile(path)
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) { Text(stringResource(R.string.projects_preview), modifier = Modifier.fillMaxWidth()) }
                TextButton(
                    onClick = {
                        actionFile = null
                        clipboard.setText(AnnotatedString(absolute))
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) { Text(stringResource(R.string.projects_copy_path), modifier = Modifier.fillMaxWidth()) }
                TextButton(
                    onClick = {
                        actionFile = null
                        onAskAboutPath(path)
                        onOpenChat()
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = stringResource(R.string.projects_ask_agent_path, path),
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        }
    }

    if (showImportDialog) {
        AlertDialog(
            onDismissRequest = { showImportDialog = false },
            title = { Text(stringResource(R.string.projects_import_title)) },
            text = {
                OutlinedTextField(
                    value = pendingProjectName,
                    onValueChange = { pendingProjectName = it },
                    label = { Text(stringResource(R.string.projects_project_name)) },
                    placeholder = { Text(stringResource(R.string.projects_project_name_hint)) },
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
                    Text(stringResource(R.string.projects_choose_folder))
                }
            },
            dismissButton = {
                TextButton(onClick = { showImportDialog = false }) {
                    Text(stringResource(R.string.projects_cancel))
                }
            },
        )
    }
    if (showLocalDialog) {
        AlertDialog(
            onDismissRequest = { showLocalDialog = false },
            title = {
                Text(
                    stringResource(
                        if (localIsNew) R.string.projects_new_workspace
                        else R.string.projects_open_local,
                    ),
                )
            },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                        SegmentedButton(
                            selected = localIsNew,
                            onClick = { localIsNew = true },
                            shape = SegmentedButtonDefaults.itemShape(index = 0, count = 2),
                        ) {
                            Text(stringResource(R.string.projects_segment_new))
                        }
                        SegmentedButton(
                            selected = !localIsNew,
                            onClick = { localIsNew = false },
                            shape = SegmentedButtonDefaults.itemShape(index = 1, count = 2),
                        ) {
                            Text(stringResource(R.string.projects_segment_local))
                        }
                    }
                    OutlinedTextField(
                        value = pendingLocalInput,
                        onValueChange = { pendingLocalInput = it },
                        label = {
                            Text(
                                stringResource(
                                    if (localIsNew) R.string.projects_workspace_name
                                    else R.string.projects_directory_path,
                                ),
                            )
                        },
                        placeholder = {
                            Text(
                                stringResource(
                                    if (localIsNew) R.string.projects_workspace_name_hint
                                    else R.string.projects_directory_hint,
                                ),
                            )
                        },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    if (!localIsNew && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && !Environment.isExternalStorageManager()) {
                        TextButton(
                            onClick = {
                                val intent = Intent(
                                    Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                                    Uri.parse("package:${context.packageName}"),
                                )
                                runCatching { context.startActivity(intent) }
                            },
                        ) {
                            Text(stringResource(R.string.projects_grant_all_files))
                        }
                    }
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        val value = pendingLocalInput.trim()
                        showLocalDialog = false
                        pendingLocalInput = ""
                        if (localIsNew) {
                            onCreateWorkspace(value)
                        } else {
                            val needsStorage = Build.VERSION.SDK_INT <= 32 &&
                                (value.startsWith("/sdcard") || value.startsWith("/storage")) &&
                                ContextCompat.checkSelfPermission(
                                    context,
                                    Manifest.permission.WRITE_EXTERNAL_STORAGE,
                                ) != PackageManager.PERMISSION_GRANTED
                            if (needsStorage) {
                                pendingPermissionPath = value
                                storagePermissionLauncher.launch(
                                    arrayOf(
                                        Manifest.permission.READ_EXTERNAL_STORAGE,
                                        Manifest.permission.WRITE_EXTERNAL_STORAGE,
                                    ),
                                )
                            } else {
                                onOpenLocalPath(value)
                            }
                        }
                    },
                    enabled = pendingLocalInput.isNotBlank(),
                ) {
                    Text(
                        stringResource(
                            if (localIsNew) R.string.projects_create
                            else R.string.projects_open,
                        ),
                    )
                }
            },
            dismissButton = {
                TextButton(onClick = { showLocalDialog = false }) {
                    Text(stringResource(R.string.projects_cancel))
                }
            },
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ProjectListPane(
    projects: List<File>,
    selected: File?,
    activeWorkspace: File?,
    busy: Boolean,
    onSelect: (File) -> Unit,
    onOpenImport: () -> Unit,
    onOpenLocal: () -> Unit,
    onRefresh: () -> Unit,
    onOpenChat: () -> Unit,
    onLongPressProject: (File) -> Unit = {},
    modifier: Modifier = Modifier,
) {
    LazyColumn(
        modifier = modifier,
        contentPadding = PaddingValues(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        item(key = "projects-actions", contentType = "header") {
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
                    Icon(AragentIcons.Outlined.CreateNewFolder, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(4.dp))
                    Text(stringResource(R.string.projects_import), maxLines = 1)
                }
                OutlinedButton(
                    onClick = onOpenLocal,
                    enabled = !busy,
                    modifier = Modifier.weight(1f),
                ) {
                    Icon(Icons.Outlined.Add, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(4.dp))
                    Text(stringResource(R.string.projects_new_or_path), maxLines = 1)
                }
                IconButton(onClick = onRefresh) {
                    Icon(
                        Icons.Outlined.Refresh,
                        contentDescription = stringResource(R.string.projects_refresh),
                    )
                }
            }
        }

        if (projects.isEmpty()) {
            item(key = "projects-empty", contentType = "empty") {
                EmptyStateCard(
                    icon = AragentIcons.Outlined.FolderOpen,
                    title = stringResource(R.string.projects_empty_title),
                    subtitle = stringResource(R.string.projects_empty_subtitle),
                    actionLabel = stringResource(R.string.projects_import_folder),
                    onAction = onOpenImport,
                )
            }
        } else {
            items(
                items = projects,
                key = { it.absolutePath },
                contentType = { "project-row" },
            ) { project ->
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
                        .combinedClickable(
                            onClick = { onSelect(project) },
                            onLongClick = { onLongPressProject(project) },
                        ),
                ) {
                    ListItem(
                        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                        leadingContent = {
                            Icon(
                                imageVector = if (isActive) AragentIcons.Outlined.FolderOpen else AragentIcons.Outlined.Folder,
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
                                StatusPill(
                                    label = stringResource(R.string.projects_active_in_chat),
                                    tone = StatusTone.Success,
                                )
                            } else {
                                Text(
                                    text = project.absolutePath,
                                    style = MaterialTheme.typography.bodySmall,
                                    fontFamily = FontFamily.Monospace,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        },
                        trailingContent = {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                if (isActive) {
                                    IconButton(onClick = onOpenChat) {
                                        Icon(
                                            imageVector = AragentIcons.AutoMirrored.Rounded.Chat,
                                            contentDescription = stringResource(R.string.projects_open_chat),
                                        )
                                    }
                                }
                                Icon(
                                    imageVector = AragentIcons.Outlined.ChevronRight,
                                    contentDescription = stringResource(R.string.projects_browse_files),
                                )
                            }
                        },
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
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
    onLongPressFile: (String) -> Unit = {},
    modifier: Modifier = Modifier,
) {
    if (project == null) {
        Box(modifier = modifier.padding(16.dp), contentAlignment = Alignment.Center) {
            EmptyStateCard(
                icon = AragentIcons.Outlined.Folder,
                title = stringResource(R.string.projects_select_project),
                subtitle = stringResource(R.string.projects_select_project_subtitle),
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
                        IconButton(
                            onClick = onBack,
                            modifier = Modifier
                                .size(AragentDimensTokens.touchTarget)
                                .semantics { role = Role.Button },
                        ) {
                            Icon(
                                imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                                contentDescription = stringResource(R.string.projects_back),
                            )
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
                            text = pluralStringResource(
                                R.plurals.projects_file_count,
                                totalFiles,
                                totalFiles,
                            ),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    StatusPill(
                        label = branch ?: stringResource(R.string.projects_no_git),
                        tone = if (branch != null) StatusTone.Info else StatusTone.Neutral,
                        leadingDot = false,
                    )
                    FilledTonalButton(onClick = onOpenChat) {
                        Text(stringResource(R.string.projects_chat))
                    }
                }

                OutlinedTextField(
                    value = query,
                    onValueChange = onQueryChange,
                    placeholder = { Text(stringResource(R.string.projects_filter_placeholder)) },
                    leadingIcon = { Icon(Icons.Outlined.Search, contentDescription = null) },
                    trailingIcon = if (query.isNotEmpty()) {
                        {
                            IconButton(onClick = { onQueryChange("") }) {
                                Icon(
                                    Icons.Outlined.Close,
                                    contentDescription = stringResource(R.string.projects_clear_filter),
                                )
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
                    icon = AragentIcons.Outlined.AccountTree,
                    title = stringResource(
                        if (totalFiles == 0) R.string.projects_empty_workspace
                        else R.string.projects_no_matching_files,
                    ),
                    subtitle = if (totalFiles == 0) {
                        stringResource(R.string.projects_no_files_found, project.name)
                    } else {
                        stringResource(R.string.projects_try_different_filter)
                    },
                )
            }
        } else {
            LazyColumn(
                modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(12.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                items(
                    items = files,
                    key = { it },
                    contentType = { "file-row" },
                ) { path ->
                    val isCode = path.substringAfterLast('.', "") in setOf(
                        "kt", "kts", "rs", "go", "ts", "js", "py", "c", "h", "toml", "yaml", "yml", "json",
                    )
                    Surface(
                        color = MaterialTheme.colorScheme.surfaceContainerLow,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier
                            .fillMaxWidth()
                            .combinedClickable(
                                onClick = { onOpenFile(path) },
                                onLongClick = { onLongPressFile(path) },
                            ),
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(
                                imageVector = if (isCode) AragentIcons.Outlined.Code else AragentIcons.Outlined.Description,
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
    loading: Boolean,
    error: String?,
    onRetry: () -> Unit,
    onExport: () -> Unit,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val canExport = !loading && error == null && content.isNotEmpty()
    Column(
        modifier = modifier.padding(horizontal = AragentSpacingTokens.md),
        verticalArrangement = Arrangement.spacedBy(AragentSpacingTokens.sm),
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
            Row(horizontalArrangement = Arrangement.spacedBy(AragentSpacingTokens.xs)) {
                TextButton(onClick = onExport, enabled = canExport) {
                    Icon(AragentIcons.Outlined.FileUpload, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(AragentSpacingTokens.xs))
                    Text(stringResource(R.string.projects_export))
                }
                IconButton(
                    onClick = onClose,
                    modifier = Modifier
                        .size(AragentDimensTokens.touchTarget)
                        .semantics { role = Role.Button },
                ) {
                    Icon(
                        Icons.Outlined.Close,
                        contentDescription = stringResource(R.string.projects_close_preview),
                    )
                }
            }
        }
        when {
            loading -> LoadingRow(label = stringResource(R.string.projects_preview_loading))
            error != null -> ErrorStateCard(
                title = stringResource(R.string.projects_preview_unavailable),
                message = error,
                actionLabel = stringResource(R.string.projects_retry),
                onAction = onRetry,
            )
            content.isEmpty() -> EmptyStateCard(
                icon = AragentIcons.Outlined.Description,
                title = stringResource(R.string.projects_preview_empty_title),
                subtitle = stringResource(R.string.projects_preview_empty_subtitle, fileName),
            )
            else -> Column(modifier = Modifier.verticalScroll(rememberScrollState())) {
                CodeBlockCard(
                    code = content,
                    language = fileName.substringAfterLast('.', "text"),
                )
            }
        }
    }
}
