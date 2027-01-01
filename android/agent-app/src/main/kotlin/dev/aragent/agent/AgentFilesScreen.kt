@file:Suppress("FunctionNaming", "TooManyFunctions")

package dev.aragent.agent

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import dev.aragent.core.ui.AragentIcons
import dev.aragent.core.ui.LocalAragentDimensTokens
import dev.aragent.core.ui.LocalAragentSpacingTokens
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private const val PROGRESS_POST_INTERVAL_MS = 200L
private const val NANOS_PER_MILLI = 1_000_000L
private const val BYTES_PER_KIB = 1024.0
private const val BYTES_PER_MIB = 1024.0 * 1024.0
private const val FILE_PREVIEW_MAX_LINES = 80
private const val PREVIEW_CHARS_PER_LINE = 120
private const val FILE_EDITOR_MIN_HEIGHT_DP = 180
private const val FILE_EDITOR_MAX_HEIGHT_DP = 560

private data class FilesProgress(val label: String, val bytes: Long, val entries: Int)

private data class EditorTarget(
    val relativePath: String,
    val readOnly: Boolean,
    val text: String,
    val notice: String?,
)

private enum class PromptMode { NewFile, NewFolder, Rename }

private data class NamePrompt(
    val mode: PromptMode,
    val initial: String,
    val targetPath: String?,
)

private class FilesLaunchers {
    var importFiles: () -> Unit = {}
    var importZip: () -> Unit = {}
    var importTree: () -> Unit = {}
    var exportZip: (String) -> Unit = {}
    var exportTree: () -> Unit = {}
}

/** Generation fence for a single import/export task's progress
 *  updates: late callbacks from an earlier task or a disposed
 *  controller can never resurrect the progress dialog. */
internal class ProgressUpdateFence {
    private var generation = 0L

    fun begin(): Long = ++generation

    fun isCurrent(token: Long): Boolean = token == generation

    fun finish(token: Long): Boolean {
        if (token != generation) return false
        generation++
        return true
    }

    fun invalidate() {
        generation++
    }
}

@Suppress("TooManyFunctions")
private class FilesController(
    private val context: Context,
    private val scope: CoroutineScope,
    rootDir: File?,
) {
    val workspace: WorkspaceFiles? = rootDir?.let { WorkspaceFiles(it) }
    var currentDir by mutableStateOf("")
    var entries by mutableStateOf<List<WorkspaceEntry>>(emptyList())
    var errorText by mutableStateOf<String?>(null)
    var showHidden by mutableStateOf(false)
    var filter by mutableStateOf("")
    var refreshTick by mutableIntStateOf(0)
    var editor by mutableStateOf<EditorTarget?>(null)
    var prompt by mutableStateOf<NamePrompt?>(null)
    var deleteTarget by mutableStateOf<WorkspaceEntry?>(null)
    var progress by mutableStateOf<FilesProgress?>(null)
    var policyTargetDir by mutableStateOf<String?>(null)
    var pendingTreeSource by mutableStateOf<String?>(null)
    var pendingZipSource by mutableStateOf<String?>(null)
    var pendingZipIsFile by mutableStateOf(false)
    var sortMode by mutableStateOf(WorkspaceSortMode.Name)
    var exportPolicy by mutableStateOf(ConflictPolicy.Rename)
    /** Mirrors the screen's `mutationsAllowed` so controller entry points
     *  stay read-only even if a dialog callback races a turn start. */
    var mutationsAllowed: Boolean = true
    private var activeJob by mutableStateOf<Job?>(null)
    private val cancelFlag = AtomicBoolean(false)
    private val progressFence = ProgressUpdateFence()
    private val errorPrefix = context.getString(R.string.files_error_generic)
    private val importLabel = context.getString(R.string.files_progress_import)
    private val exportLabel = context.getString(R.string.files_progress_export)

    fun reloadSoon() {
        refreshTick += 1
    }

    fun showError(reason: String?) {
        errorText = reason?.takeIf { it.isNotBlank() }?.let { "$errorPrefix: $it" }
    }

    fun refuseReadOnly() {
        showError(context.getString(R.string.files_read_only_running))
    }

    suspend fun loadEntries(ws: WorkspaceFiles) {
        val loaded = withContext(Dispatchers.IO) { ws.list(currentDir, showHidden) }
        loaded.fold(
            onSuccess = { entries = it },
            onFailure = {
                entries = emptyList()
                showError(it.message)
            },
        )
    }

    fun goUp() {
        currentDir = currentDir.substringBeforeLast('/', "")
    }

    fun openEntry(entry: WorkspaceEntry) {
        if (entry.isDirectory) {
            currentDir = entry.relativePath
            return
        }
        val ws = workspace ?: return
        scope.launch {
            val result = withContext(Dispatchers.IO) { ws.read(entry.relativePath) }
            editor = editorTargetFor(entry.relativePath, result, context)
        }
    }

    fun launchTask(
        label: String,
        block: (isCancelled: () -> Boolean, onProgress: (Long, Int) -> Unit) -> ImportResult,
    ) {
        if (activeJob?.isActive == true) return
        val token = progressFence.begin()
        cancelFlag.set(false)
        progress = FilesProgress(label, 0L, 0)
        activeJob = scope.launch {
            val lastPost = AtomicLong(0L)
            val result = withContext(Dispatchers.IO) {
                runImportBlock {
                    block(
                        { cancelFlag.get() },
                        { bytes, count ->
                            val now = System.nanoTime() / NANOS_PER_MILLI
                            if (now - lastPost.get() >= PROGRESS_POST_INTERVAL_MS) {
                                lastPost.set(now)
                                scope.launch(Dispatchers.Main.immediate) {
                                    if (progressFence.isCurrent(token)) {
                                        progress = FilesProgress(label, bytes, count)
                                    }
                                }
                            }
                        },
                    )
                }
            }
            if (progressFence.finish(token)) {
                progress = null
                activeJob = null
            }
            if (result is ImportResult.Failure) showError(result.reason)
            if (result is ImportResult.Success) reloadSoon()
        }
    }

    fun cancelTask() {
        cancelFlag.set(true)
    }

    fun dispose() {
        progressFence.invalidate()
        cancelFlag.set(true)
        activeJob?.cancel()
        activeJob = null
        progress = null
    }

    fun importDocuments(uris: List<Uri>) {
        if (!mutationsAllowed) {
            refuseReadOnly()
            return
        }
        val ws = workspace ?: return
        val targetDir = currentDir
        importDocuments(context, ws, targetDir, uris, ::launchTask)
    }

    fun importZip(uri: Uri) {
        if (!mutationsAllowed) {
            refuseReadOnly()
            return
        }
        val ws = workspace ?: return
        val targetDir = currentDir
        launchTask(importLabel) { cancelled, onProgress ->
            val input = context.contentResolver.openInputStream(uri)
            if (input == null) {
                ImportResult.Failure("cannot open zip")
            } else {
                input.use {
                    WorkspaceArchives.importZip(
                        input = it,
                        tempDir = context.cacheDir,
                        workspace = ws,
                        targetDir = targetDir,
                        isCancelled = cancelled,
                        onProgress = onProgress,
                    )
                }
            }
        }
    }

    fun importTree(uri: Uri) {
        if (!mutationsAllowed) {
            refuseReadOnly()
            return
        }
        val ws = workspace ?: return
        val targetDir = currentDir
        launchTask(importLabel) { cancelled, onProgress ->
            val reader = SafTreeReader(context.contentResolver, uri)
            WorkspaceTreeImport.importTree(
                reader = reader,
                rootId = reader.rootDocumentId(),
                workspace = ws,
                targetDir = targetDir,
                isCancelled = cancelled,
                onProgress = onProgress,
            )
        }
    }

    fun beginExportZip(relativePath: String = currentDir, isDirectory: Boolean = true): String {
        pendingZipSource = relativePath
        pendingZipIsFile = !isDirectory
        val base = if (isDirectory) workspaceName(relativePath) else relativePath.substringAfterLast('/')
        return "$base.zip"
    }

    fun exportZip(uri: Uri?) {
        val sourcePath = pendingZipSource
        val sourceIsFile = pendingZipIsFile
        pendingZipSource = null
        pendingZipIsFile = false
        val ws = workspace ?: return
        if (uri == null || sourcePath == null) return
        launchTask(exportLabel) { cancelled, onProgress ->
            val out = context.contentResolver.openOutputStream(uri, "wt")
            if (out == null) {
                ImportResult.Failure("cannot open export target")
            } else {
                out.use {
                    if (sourceIsFile) {
                        WorkspaceArchives.exportZipFile(
                            workspace = ws,
                            relativePath = sourcePath,
                            output = it,
                            isCancelled = cancelled,
                            onProgress = onProgress,
                        )
                    } else {
                        WorkspaceArchives.exportZip(
                            workspace = ws,
                            sourceDir = sourcePath,
                            output = it,
                            isCancelled = cancelled,
                            onProgress = onProgress,
                        )
                    }
                }
            }
        }
    }

    fun beginExportTree() {
        exportPolicy = ConflictPolicy.Rename
        policyTargetDir = currentDir
    }

    fun confirmPolicy(policy: ConflictPolicy) {
        exportPolicy = policy
        pendingTreeSource = policyTargetDir
        policyTargetDir = null
    }

    fun exportTree(uri: Uri?) {
        val targetDir = pendingTreeSource
        pendingTreeSource = null
        val ws = workspace ?: return
        if (uri == null || targetDir == null) return
        val policy = exportPolicy
        launchTask(exportLabel) { cancelled, onProgress ->
            val writer = SafTreeWriter(context.contentResolver, uri)
            WorkspaceArchives.exportFolderToTree(
                workspace = ws,
                sourceDir = targetDir,
                tree = writer,
                policy = policy,
                isCancelled = cancelled,
                onProgress = onProgress,
            )
        }
    }

    fun confirmName(name: String) {
        if (!mutationsAllowed) {
            prompt = null
            refuseReadOnly()
            return
        }
        val currentPrompt = prompt
        val ws = workspace
        prompt = null
        if (currentPrompt != null && ws != null) {
            val invalid = validateWorkspaceName(name)
            if (invalid != null) {
                showError(invalid)
            } else {
                createOrRename(ws, currentPrompt, name)
            }
        }
    }

    private fun createOrRename(ws: WorkspaceFiles, currentPrompt: NamePrompt, name: String) {
        val targetDir = currentDir
        scope.launch {
            val result = withContext(Dispatchers.IO) {
                when (currentPrompt.mode) {
                    PromptMode.NewFile -> ws.createFile(joinRelative(targetDir, name))
                    PromptMode.NewFolder -> ws.createDirectory(joinRelative(targetDir, name))
                    PromptMode.Rename ->
                        currentPrompt.targetPath?.let { ws.rename(it, name) }
                            ?: Result.failure(IllegalArgumentException("missing target"))
                }
            }
            if (result.isFailure) showError(result.exceptionOrNull()?.message) else reloadSoon()
        }
    }

    fun confirmDelete() {
        if (!mutationsAllowed) {
            deleteTarget = null
            refuseReadOnly()
        } else {
            val target = deleteTarget ?: return
            deleteTarget = null
            val ws = workspace ?: return
            scope.launch {
                val result = withContext(Dispatchers.IO) { ws.delete(target.relativePath) }
                if (result.isFailure) showError(result.exceptionOrNull()?.message) else reloadSoon()
            }
        }
    }

    fun saveEditor(content: String) {
        if (!mutationsAllowed) {
            editor = null
            refuseReadOnly()
        } else {
            val target = editor ?: return
            val ws = workspace ?: return
            scope.launch {
                val result = withContext(Dispatchers.IO) {
                    ws.writeText(target.relativePath, content)
                }
                if (result.isSuccess) {
                    editor = null
                    reloadSoon()
                } else {
                    editor = target.copy(notice = result.exceptionOrNull()?.message ?: errorPrefix)
                }
            }
        }
    }
}

@Composable
internal fun AgentFilesScreen(
    rootDir: File?,
    mutationsAllowed: Boolean,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val controller = remember(rootDir?.absolutePath) { FilesController(context, scope, rootDir) }
    controller.mutationsAllowed = mutationsAllowed
    val launchers = rememberFilesLaunchers(controller, mutationsAllowed)
    LaunchedEffect(
        controller,
        controller.workspace,
        controller.currentDir,
        controller.showHidden,
        controller.refreshTick,
    ) {
        val ws = controller.workspace ?: return@LaunchedEffect
        controller.loadEntries(ws)
    }
    BackHandler(enabled = controller.currentDir.isNotEmpty()) {
        controller.goUp()
    }
    DisposableEffect(controller) {
        onDispose { controller.dispose() }
    }
    FilesContent(controller, launchers, mutationsAllowed, onBack, modifier)
}

@Composable
private fun rememberFilesLaunchers(controller: FilesController, mutationsAllowed: Boolean): FilesLaunchers {
    val launchers = remember(controller) { FilesLaunchers() }
    val importFilesLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenMultipleDocuments(),
    ) { uris ->
        if (uris.isNotEmpty()) {
            if (mutationsAllowed) controller.importDocuments(uris) else controller.refuseReadOnly()
        }
    }
    val importZipLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocument(),
    ) { uri ->
        if (uri != null) {
            if (mutationsAllowed) controller.importZip(uri) else controller.refuseReadOnly()
        }
    }
    val treeImportLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocumentTree(),
    ) { uri ->
        if (uri != null) {
            if (mutationsAllowed) controller.importTree(uri) else controller.refuseReadOnly()
        }
    }
    val treeExportLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocumentTree(),
    ) { uri -> controller.exportTree(uri) }
    val zipExportLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.CreateDocument("application/zip"),
    ) { uri -> controller.exportZip(uri) }
    SideEffect {
        launchers.importFiles = { importFilesLauncher.launch(arrayOf("*/*")) }
        launchers.importZip = {
            importZipLauncher.launch(arrayOf("application/zip", "application/x-zip-compressed"))
        }
        launchers.importTree = { treeImportLauncher.launch(null) }
        launchers.exportZip = { name -> zipExportLauncher.launch(name) }
        launchers.exportTree = { treeExportLauncher.launch(null) }
    }
    return launchers
}

@Composable
private fun FilesContent(
    controller: FilesController,
    launchers: FilesLaunchers,
    mutationsAllowed: Boolean,
    onBack: () -> Unit,
    modifier: Modifier,
) {
    val spacing = LocalAragentSpacingTokens.current
    val filteredEntries = remember(controller.entries, controller.filter, controller.sortMode) {
        val query = controller.filter.trim().lowercase()
        val visible = if (query.isEmpty()) {
            controller.entries
        } else {
            controller.entries.filter { it.name.lowercase().contains(query) }
        }
        sortWorkspaceEntries(visible, controller.sortMode)
    }
    Column(modifier = modifier.fillMaxSize()) {
        FilesTopBar(controller, launchers, mutationsAllowed, onBack)
        if (!mutationsAllowed) {
            Text(
                text = stringResource(R.string.files_read_only_running),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = spacing.md, vertical = spacing.xs),
            )
        }
        if (controller.currentDir.isNotEmpty()) {
            Text(
                text = "/${controller.currentDir}",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(horizontal = spacing.md, vertical = spacing.xxs),
            )
        }
        OutlinedTextField(
            value = controller.filter,
            onValueChange = { controller.filter = it },
            singleLine = true,
            label = { Text(stringResource(R.string.files_filter)) },
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = spacing.md, vertical = spacing.xs),
        )
        FilesErrorBanner(controller)
        FilesList(controller, launchers, filteredEntries, mutationsAllowed, Modifier.weight(1f).fillMaxWidth())
        Text(
            text = stringResource(R.string.files_picker_hint),
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = spacing.md, vertical = spacing.xs),
        )
    }
    FilesDialogs(controller, launchers, mutationsAllowed)
}

@Composable
private fun FilesErrorBanner(controller: FilesController) {
    val spacing = LocalAragentSpacingTokens.current
    controller.errorText?.let { message ->
        Surface(
            color = MaterialTheme.colorScheme.errorContainer,
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = spacing.md, vertical = spacing.xs),
        ) {
            Row(
                modifier = Modifier.padding(spacing.sm),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = message,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onErrorContainer,
                    modifier = Modifier.weight(1f),
                )
                TextButton(onClick = { controller.errorText = null }) {
                    Text(stringResource(R.string.files_dismiss))
                }
            }
        }
    }
}

@Composable
private fun FilesList(
    controller: FilesController,
    launchers: FilesLaunchers,
    entries: List<WorkspaceEntry>,
    mutationsAllowed: Boolean,
    modifier: Modifier,
) {
    val spacing = LocalAragentSpacingTokens.current
    LazyColumn(modifier = modifier) {
        if (entries.isEmpty()) {
            item {
                Text(
                    text = stringResource(R.string.files_empty),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(spacing.md),
                )
            }
        }
        items(entries, key = { it.relativePath }) { entry ->
            FilesEntryRow(
                entry = entry,
                mutationsAllowed = mutationsAllowed,
                onClick = { controller.openEntry(entry) },
                onAction = { action ->
                    when (action) {
                        EntryRowAction.Rename ->
                            controller.prompt = NamePrompt(PromptMode.Rename, entry.name, entry.relativePath)
                        EntryRowAction.Export -> launchers.exportZip(
                            controller.beginExportZip(entry.relativePath, entry.isDirectory),
                        )
                        EntryRowAction.Delete -> controller.deleteTarget = entry
                    }
                },
            )
        }
    }
}

@Composable
private fun FilesTopBar(
    controller: FilesController,
    launchers: FilesLaunchers,
    mutationsAllowed: Boolean,
    onBack: () -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    var actionsOpen by remember { mutableStateOf(false) }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = dimens.touchTarget)
            .padding(horizontal = spacing.xs),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(
            onClick = { if (controller.currentDir.isEmpty()) onBack() else controller.goUp() },
            modifier = Modifier.size(dimens.touchTarget),
        ) {
            Icon(
                imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                contentDescription = stringResource(
                    if (controller.currentDir.isEmpty()) R.string.back else R.string.files_up,
                ),
            )
        }
        Text(
            text = stringResource(R.string.files_title),
            style = MaterialTheme.typography.titleMedium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        IconButton(onClick = controller::reloadSoon, modifier = Modifier.size(dimens.touchTarget)) {
            Icon(AragentIcons.Outlined.Refresh, contentDescription = stringResource(R.string.files_refresh))
        }
        IconButton(onClick = { actionsOpen = true }, modifier = Modifier.size(dimens.touchTarget)) {
            Icon(Icons.Outlined.MoreVert, contentDescription = stringResource(R.string.files_actions))
        }
        FilesActionsMenu(actionsOpen, controller, launchers, mutationsAllowed) { actionsOpen = false }
    }
}

@Composable
private fun FilesActionsMenu(
    expanded: Boolean,
    controller: FilesController,
    launchers: FilesLaunchers,
    mutationsAllowed: Boolean,
    onDismiss: () -> Unit,
) {
    DropdownMenu(expanded = expanded, onDismissRequest = onDismiss) {
        if (mutationsAllowed) {
            ActionsMenuItem(
                label = R.string.files_new_file,
                onDismiss = onDismiss,
                action = { controller.prompt = NamePrompt(PromptMode.NewFile, "", null) },
            )
            ActionsMenuItem(
                label = R.string.files_new_folder,
                onDismiss = onDismiss,
                action = { controller.prompt = NamePrompt(PromptMode.NewFolder, "", null) },
            )
            ActionsMenuItem(R.string.files_import_files, onDismiss, action = launchers.importFiles)
            ActionsMenuItem(R.string.files_import_zip, onDismiss, action = launchers.importZip)
            ActionsMenuItem(R.string.files_import_folder, onDismiss, action = launchers.importTree)
            ActionsMenuItem(
                label = R.string.files_export_zip,
                onDismiss = onDismiss,
                action = { launchers.exportZip(controller.beginExportZip()) },
            )
            ActionsMenuItem(
                R.string.files_export_folder,
                onDismiss,
                action = { controller.beginExportTree() },
            )
        }
        ActionsMenuItem(
            label = R.string.files_sort,
            detail = stringResource(sortModeLabel(controller.sortMode)),
            onDismiss = onDismiss,
            action = { controller.sortMode = nextSortMode(controller.sortMode) },
        )
        ActionsMenuItem(
            label = if (controller.showHidden) R.string.files_hide_hidden else R.string.files_show_hidden,
            onDismiss = onDismiss,
            action = { controller.showHidden = !controller.showHidden },
        )
    }
}

@Composable
private fun ActionsMenuItem(
    label: Int,
    onDismiss: () -> Unit,
    action: () -> Unit,
    detail: String? = null,
) {
    DropdownMenuItem(
        modifier = Modifier.clip(MaterialTheme.shapes.small),
        text = { Text(if (detail == null) stringResource(label) else "${stringResource(label)}: $detail") },
        onClick = {
            onDismiss()
            action()
        },
    )
}

private fun sortModeLabel(mode: WorkspaceSortMode): Int = when (mode) {
    WorkspaceSortMode.Name -> R.string.files_sort_name
    WorkspaceSortMode.Size -> R.string.files_sort_size
    WorkspaceSortMode.Modified -> R.string.files_sort_modified
}

private fun nextSortMode(mode: WorkspaceSortMode): WorkspaceSortMode = when (mode) {
    WorkspaceSortMode.Name -> WorkspaceSortMode.Size
    WorkspaceSortMode.Size -> WorkspaceSortMode.Modified
    WorkspaceSortMode.Modified -> WorkspaceSortMode.Name
}

private enum class EntryRowAction { Rename, Export, Delete }

@Composable
private fun FilesEntryRow(
    entry: WorkspaceEntry,
    mutationsAllowed: Boolean,
    onClick: () -> Unit,
    onAction: (EntryRowAction) -> Unit,
) {
    val spacing = LocalAragentSpacingTokens.current
    val dimens = LocalAragentDimensTokens.current
    var menuOpen by remember { mutableStateOf(false) }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = dimens.touchTarget)
            .clip(MaterialTheme.shapes.small)
            .clickable(onClick = onClick)
            .padding(horizontal = spacing.md),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        Icon(
            imageVector = if (entry.isDirectory) AragentIcons.Outlined.Folder else AragentIcons.Outlined.FileText,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(dimens.iconMd),
        )
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = entry.name,
                style = MaterialTheme.typography.bodyLarge,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (!entry.isDirectory) {
                Text(
                    text = "${formatWorkspaceBytes(entry.size)} · ${formatWorkspaceTime(entry.lastModifiedMs)}",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (mutationsAllowed) {
            IconButton(onClick = { menuOpen = true }, modifier = Modifier.size(dimens.touchTarget)) {
                Icon(Icons.Outlined.MoreVert, contentDescription = stringResource(R.string.files_entry_actions))
            }
            EntryRowActionMenu(
                expanded = menuOpen,
                onDismiss = { menuOpen = false },
                onAction = onAction,
            )
        }
    }
}

@Composable
@Suppress("FunctionNaming")
private fun EntryRowActionMenu(
    expanded: Boolean,
    onDismiss: () -> Unit,
    onAction: (EntryRowAction) -> Unit,
) {
    DropdownMenu(expanded = expanded, onDismissRequest = onDismiss) {
        DropdownMenuItem(
            modifier = Modifier.clip(MaterialTheme.shapes.small),
            text = { Text(stringResource(R.string.files_rename)) },
            onClick = {
                onDismiss()
                onAction(EntryRowAction.Rename)
            },
        )
        DropdownMenuItem(
            modifier = Modifier.clip(MaterialTheme.shapes.small),
            text = { Text(stringResource(R.string.files_export_file)) },
            onClick = {
                onDismiss()
                onAction(EntryRowAction.Export)
            },
        )
        DropdownMenuItem(
            modifier = Modifier.clip(MaterialTheme.shapes.small),
            text = { Text(stringResource(R.string.files_delete)) },
            onClick = {
                onDismiss()
                onAction(EntryRowAction.Delete)
            },
        )
    }
}

@Composable
private fun FilesDialogs(
    controller: FilesController,
    launchers: FilesLaunchers,
    mutationsAllowed: Boolean,
) {
    controller.prompt?.let { currentPrompt ->
        NamePromptDialog(
            prompt = currentPrompt,
            onDismiss = { controller.prompt = null },
            onConfirm = { name ->
                if (mutationsAllowed) {
                    controller.confirmName(name)
                } else {
                    controller.prompt = null
                    controller.refuseReadOnly()
                }
            },
        )
    }
    controller.deleteTarget?.let { target ->
        DeleteConfirmDialog(
            entry = target,
            onDismiss = { controller.deleteTarget = null },
            onConfirm = {
                if (mutationsAllowed) {
                    controller.confirmDelete()
                } else {
                    controller.deleteTarget = null
                    controller.refuseReadOnly()
                }
            },
        )
    }
    controller.editor?.let { target ->
        FileEditorDialog(
            target = target,
            mutationsAllowed = mutationsAllowed,
            onDismiss = { controller.editor = null },
            onSave = controller::saveEditor,
        )
    }
    controller.progress?.let { current ->
        ProgressDialog(progress = current, onCancel = controller::cancelTask)
    }
    controller.policyTargetDir?.let {
        ConflictPolicyDialog(
            initial = controller.exportPolicy,
            onDismiss = { controller.policyTargetDir = null },
            onConfirm = { policy ->
                controller.confirmPolicy(policy)
                launchers.exportTree()
            },
        )
    }
}

@Suppress("TooGenericExceptionCaught")
private fun runImportBlock(block: () -> ImportResult): ImportResult =
    try {
        block()
    } catch (error: CancellationException) {
        throw error
    } catch (error: Exception) {
        ImportResult.Failure(error.message ?: "task failed")
    }

private fun workspaceName(currentDir: String): String =
    currentDir.substringAfterLast('/').ifBlank { "workspace" }

private fun joinRelative(dir: String, name: String): String =
    if (dir.isEmpty()) name else "$dir/$name"

private fun editorTargetFor(
    path: String,
    result: WorkspaceReadResult,
    context: Context,
): EditorTarget = when (result) {
    is WorkspaceReadResult.Text -> EditorTarget(path, readOnly = false, text = result.content, notice = null)
    is WorkspaceReadResult.TooLarge -> EditorTarget(
        path,
        readOnly = true,
        text = result.preview,
        notice = context.getString(R.string.files_too_large_preview, formatWorkspaceBytes(result.size)),
    )
    is WorkspaceReadResult.Binary -> EditorTarget(
        path,
        readOnly = true,
        text = result.preview,
        notice = context.getString(R.string.files_binary_preview, formatWorkspaceBytes(result.size)),
    )
    is WorkspaceReadResult.Failure -> EditorTarget(path, readOnly = true, text = "", notice = result.reason)
}

internal fun formatWorkspaceBytes(bytes: Long): String = when {
    bytes >= BYTES_PER_MIB.toLong() -> String.format(java.util.Locale.US, "%.1f MiB", bytes / BYTES_PER_MIB)
    bytes >= BYTES_PER_KIB.toLong() -> String.format(java.util.Locale.US, "%.1f KiB", bytes / BYTES_PER_KIB)
    else -> "$bytes B"
}

internal fun formatWorkspaceTime(ms: Long): String =
    java.text.DateFormat.getDateTimeInstance(java.text.DateFormat.SHORT, java.text.DateFormat.SHORT)
        .format(java.util.Date(ms))

private fun importDocuments(
    context: Context,
    workspace: WorkspaceFiles,
    currentDir: String,
    uris: List<Uri>,
    launchTask: (
        String,
        (isCancelled: () -> Boolean, onProgress: (Long, Int) -> Unit) -> ImportResult,
    ) -> Unit,
) {
    val label = context.getString(R.string.files_progress_import)
    launchTask(label) { cancelled, onProgress ->
        var files = 0
        var bytes = 0L
        for (uri in uris) {
            if (cancelled()) return@launchTask ImportResult.Cancelled
            val name = displayName(context, uri)
            val input = context.contentResolver.openInputStream(uri)
            if (input == null) return@launchTask ImportResult.Failure("cannot open $uri")
            val result = input.use {
                WorkspaceArchives.importStreamAsFile(
                    input = it,
                    workspace = workspace,
                    targetDir = currentDir,
                    displayName = name,
                    isCancelled = cancelled,
                    onProgress = { copied ->
                        onProgress(bytes + copied, files)
                    },
                )
            }
            when (result) {
                is ImportResult.Success -> {
                    files += 1
                    bytes += result.bytes
                }
                is ImportResult.Failure -> return@launchTask result
                ImportResult.Cancelled -> return@launchTask ImportResult.Cancelled
            }
        }
        ImportResult.Success(files = files, dirs = 0, bytes = bytes, skipped = 0)
    }
}

private fun displayName(context: Context, uri: Uri): String? {
    val projection = arrayOf(OpenableColumns.DISPLAY_NAME)
    val cursor = runCatching {
        context.contentResolver.query(uri, projection, null, null, null)
    }.getOrNull() ?: return null
    return cursor.use { c ->
        if (c.moveToFirst()) c.getString(0) else null
    }
}

@Composable
private fun NamePromptDialog(
    prompt: NamePrompt,
    onDismiss: () -> Unit,
    onConfirm: (String) -> Unit,
) {
    var value by remember(prompt) { mutableStateOf(prompt.initial) }
    val title = when (prompt.mode) {
        PromptMode.NewFile -> stringResource(R.string.files_new_file)
        PromptMode.NewFolder -> stringResource(R.string.files_new_folder)
        PromptMode.Rename -> stringResource(R.string.files_rename)
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            OutlinedTextField(
                value = value,
                onValueChange = { value = it },
                singleLine = true,
                label = { Text(stringResource(R.string.files_name_hint)) },
            )
        },
        confirmButton = {
            TextButton(onClick = { onConfirm(value.trim()) }) { Text(stringResource(R.string.files_save)) }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel)) }
        },
    )
}

@Composable
private fun DeleteConfirmDialog(
    entry: WorkspaceEntry,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.files_delete)) },
        text = {
            Text(
                stringResource(
                    R.string.files_delete_confirm,
                    entry.relativePath,
                ),
            )
        },
        confirmButton = {
            TextButton(onClick = onConfirm) { Text(stringResource(R.string.files_delete)) }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel)) }
        },
    )
}

@Composable
private fun FileEditorDialog(
    target: EditorTarget,
    mutationsAllowed: Boolean,
    onDismiss: () -> Unit,
    onSave: (String) -> Unit,
) {
    var text by remember(target.relativePath) { mutableStateOf(target.text) }
    val readOnly = target.readOnly || !mutationsAllowed
    val spacing = LocalAragentSpacingTokens.current
    Dialog(onDismissRequest = onDismiss) {
        Surface(
            shape = MaterialTheme.shapes.large,
            color = MaterialTheme.colorScheme.surface,
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = FILE_EDITOR_MAX_HEIGHT_DP.dp),
        ) {
            Column(modifier = Modifier.padding(spacing.md)) {
                Text(
                    text = target.relativePath,
                    style = MaterialTheme.typography.titleSmall,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                EditorNotice(target, readOnly)
                OutlinedTextField(
                    value = if (target.readOnly) text.take(FILE_PREVIEW_MAX_LINES * PREVIEW_CHARS_PER_LINE) else text,
                    onValueChange = { text = it },
                    readOnly = readOnly,
                    modifier = Modifier
                        .fillMaxWidth()
                        .weight(1f, fill = false)
                        .heightIn(min = FILE_EDITOR_MIN_HEIGHT_DP.dp),
                )
                Row(
                    modifier = Modifier.fillMaxWidth().padding(top = spacing.sm),
                    horizontalArrangement = Arrangement.End,
                ) {
                    TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel)) }
                    if (!readOnly) {
                        TextButton(onClick = { onSave(text) }) {
                            Text(stringResource(R.string.files_save))
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun EditorNotice(target: EditorTarget, readOnly: Boolean) {
    val spacing = LocalAragentSpacingTokens.current
    val notice = target.notice
    if (notice != null) {
        Text(
            text = notice,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(vertical = spacing.xs),
        )
    } else if (readOnly) {
        Text(
            text = stringResource(R.string.files_read_only_running),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(vertical = spacing.xs),
        )
    }
}

@Composable
private fun ProgressDialog(progress: FilesProgress, onCancel: () -> Unit) {
    val spacing = LocalAragentSpacingTokens.current
    AlertDialog(
        onDismissRequest = {},
        title = { Text(progress.label) },
        text = {
            Column {
                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                Text(
                    text = "${formatWorkspaceBytes(progress.bytes)} · ${progress.entries}",
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.padding(top = spacing.xs),
                )
            }
        },
        confirmButton = {
            TextButton(onClick = onCancel) { Text(stringResource(R.string.files_cancel_task)) }
        },
    )
}

@Composable
private fun ConflictPolicyDialog(
    initial: ConflictPolicy,
    onDismiss: () -> Unit,
    onConfirm: (ConflictPolicy) -> Unit,
) {
    var selected by remember { mutableStateOf(initial) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.files_conflict_title)) },
        text = {
            Column {
                ConflictOption(R.string.files_conflict_overwrite, selected == ConflictPolicy.Overwrite) {
                    selected = ConflictPolicy.Overwrite
                }
                ConflictOption(R.string.files_conflict_skip, selected == ConflictPolicy.Skip) {
                    selected = ConflictPolicy.Skip
                }
                ConflictOption(R.string.files_conflict_rename, selected == ConflictPolicy.Rename) {
                    selected = ConflictPolicy.Rename
                }
            }
        },
        confirmButton = {
            TextButton(onClick = { onConfirm(selected) }) { Text(stringResource(R.string.files_save)) }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel)) }
        },
    )
}

@Composable
private fun ConflictOption(label: Int, selected: Boolean, onClick: () -> Unit) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(MaterialTheme.shapes.small)
            .clickable(onClick = onClick)
            .padding(vertical = LocalAragentSpacingTokens.current.xs),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        androidx.compose.material3.RadioButton(selected = selected, onClick = onClick)
        Text(text = stringResource(label), modifier = Modifier.padding(start = LocalAragentSpacingTokens.current.xs))
    }
}
