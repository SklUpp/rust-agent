package dev.aragent.feature.projects

import android.net.Uri
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.workspace.WorkspaceSafRepository
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

data class ProjectUiState(
    val projects: List<File> = emptyList(),
    val selected: File? = null,
    val branch: String? = null,
    val files: List<String> = emptyList(),
    val selectedFile: String? = null,
    val preview: String = "",
    val previewLoading: Boolean = false,
    val previewError: String? = null,
    val busy: Boolean = false,
    val status: String? = null,
    val error: String? = null,
)
class ProjectsViewModel(
    private val workspaces: WorkspaceSafRepository,
    private val onWorkspaceSelected: (File) -> Unit = {},
) : ViewModel() {

    private val _state = MutableStateFlow(ProjectUiState())
    val state: StateFlow<ProjectUiState> = _state.asStateFlow()

    init {
        refresh()
    }

    fun refresh() {
        _state.update { it.copy(projects = workspaces.projects()) }
    }

    fun importTree(treeUri: Uri, projectName: String) {
        val name = projectName.trim()
        if (name.isEmpty()) {
            _state.update { it.copy(error = "Project name required") }
            return
        }
        AragentLog.i(AragentLog.TAG_UI, "ProjectsViewModel.importTree name=$name")
        _state.update { it.copy(busy = true, error = null, status = "Importing…") }
        viewModelScope.launch {
            withContext(Dispatchers.IO) { workspaces.importTree(treeUri, name) }
                .onSuccess { imported ->
                    AragentLog.i(AragentLog.TAG_UI, "ProjectsViewModel.importTree ok dir=${imported.name}")
                    _state.update {
                        it.copy(
                            busy = false,
                            status = "Imported ${imported.name}",
                            projects = workspaces.projects(),
                        )
                    }
                    select(imported)
                }
                .onFailure { error ->
                    AragentLog.e(AragentLog.TAG_UI, "ProjectsViewModel.importTree failed", error)
                    _state.update {
                        it.copy(busy = false, status = null, error = error.message ?: "Import failed")
                    }
                }
        }
    }
    fun createWorkspace(projectName: String) {
        val name = projectName.trim()
        if (name.isEmpty()) {
            _state.update { it.copy(error = "Project name required") }
            return
        }
        _state.update { it.copy(busy = true, error = null, status = null) }
        viewModelScope.launch {
            withContext(Dispatchers.IO) { workspaces.createWorkspace(name) }
                .onSuccess { created ->
                    _state.update {
                        it.copy(
                            busy = false,
                            status = "Created ${created.name}",
                            projects = workspaces.projects(),
                        )
                    }
                    select(created)
                }
                .onFailure { error ->
                    _state.update {
                        it.copy(busy = false, error = error.message ?: "Create failed")
                    }
                }
        }
    }

    fun openLocalPath(path: String) {
        val trimmed = path.trim()
        if (trimmed.isEmpty()) {
            _state.update { it.copy(error = "Directory path required") }
            return
        }
        _state.update { it.copy(busy = true, error = null, status = null) }
        viewModelScope.launch {
            withContext(Dispatchers.IO) { workspaces.addLocalProject(trimmed) }
                .onSuccess { dir ->
                    _state.update {
                        it.copy(
                            busy = false,
                            status = "Opened ${dir.name}",
                            projects = workspaces.projects(),
                        )
                    }
                    select(dir)
                }
                .onFailure { error ->
                    _state.update {
                        it.copy(busy = false, error = error.message ?: "Cannot open path")
                    }
                }
        }
    }

    fun select(project: File) {
        AragentLog.i(AragentLog.TAG_UI, "ProjectsViewModel.select project=${project.name}")
        _state.update {
            it.copy(
                selected = project,
                busy = true,
                error = null,
                selectedFile = null,
                preview = "",
                previewLoading = false,
                previewError = null,
            )
        }
        onWorkspaceSelected(project)
        viewModelScope.launch {
            val snapshot = withContext(Dispatchers.IO) {
                val files = project.walkTopDown()
                    .onEnter { it.name != ".git" }
                    .filter { it.isFile }
                    .take(MAX_FILES)
                    .map { it.relativeTo(project).invariantSeparatorsPath }
                    .sorted()
                    .toList()
                ProjectSnapshot(
                    branch = readBranch(project),
                    files = files,
                )
            }
            _state.update { current ->
                if (current.selected != project) {
                    current
                } else {
                    current.copy(
                        busy = false,
                        branch = snapshot.branch,
                        files = snapshot.files,
                    )
                }
            }
        }
    }

    fun openFile(relativePath: String) {
        val project = _state.value.selected ?: return
        _state.update {
            it.copy(
                selectedFile = relativePath,
                preview = "",
                previewLoading = true,
                previewError = null,
            )
        }
        viewModelScope.launch {
            val text = withContext(Dispatchers.IO) { readPreview(project, relativePath) }
            _state.update { current ->
                if (current.selectedFile != relativePath) {
                    current
                } else {
                    current.copy(
                        preview = text.orEmpty(),
                        previewLoading = false,
                        previewError = if (text == null) "Binary or unreadable file" else null,
                    )
                }
            }
        }
    }

    fun clearPreview() {
        _state.update {
            it.copy(
                selectedFile = null,
                preview = "",
                previewLoading = false,
                previewError = null,
            )
        }
    }

    fun exportPreview(treeUri: Uri) {
        val preview = _state.value.preview
        if (preview.isEmpty()) {
            _state.update { it.copy(error = "Open a file before exporting") }
            return
        }
        viewModelScope.launch {
            withContext(Dispatchers.IO) {
                workspaces.exportText(treeUri, "agent-preview.txt", preview)
            }.onSuccess {
                _state.update { it.copy(status = "Preview exported") }
            }.onFailure { error ->
                _state.update { it.copy(error = error.message ?: "Export failed") }
            }
        }
    }
    fun dismissError() {
        _state.update { it.copy(error = null) }
    }

    fun dismissStatus() {
        _state.update { it.copy(status = null) }
    }

    private data class ProjectSnapshot(val branch: String?, val files: List<String>)

    private fun readBranch(project: File): String? = runCatching {
        val head = File(project, ".git/HEAD")
        if (!head.isFile) return@runCatching null
        val bytes = ByteArray(MAX_HEAD_BYTES)
        val read = head.inputStream().use { it.read(bytes) }
        if (read <= 0) return@runCatching null
        val text = String(bytes, 0, read, Charsets.UTF_8).lineSequence().firstOrNull()?.trim()
            ?: return@runCatching null
        text.removePrefix("ref: refs/heads/").ifBlank { null }
    }.getOrNull()

    private fun readPreview(project: File, relativePath: String): String? = runCatching {
        val target = File(project, relativePath)
        if (!target.canonicalPath.startsWith(project.canonicalPath + File.separator)) return@runCatching null
        if (!target.isFile || target.length() > MAX_PREVIEW_BYTES) return@runCatching null
        target.readText()
    }.getOrNull()

    companion object {
        private const val MAX_FILES = 1_000
        private const val MAX_PREVIEW_BYTES = 64L * 1024
        private const val MAX_HEAD_BYTES = 4 * 1024
    }
}
