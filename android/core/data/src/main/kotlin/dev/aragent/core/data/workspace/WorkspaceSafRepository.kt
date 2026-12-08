package dev.aragent.core.data.workspace

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.documentfile.provider.DocumentFile
import dev.aragent.core.data.log.AragentLog
import java.io.File
import java.io.FileOutputStream
import java.util.UUID
import java.util.concurrent.locks.ReentrantLock
/**
 * Two-phase SAF document replacement. Kept separate from Android APIs so the
 * failure/restore path is unit-testable.
 */
internal object ExportSwap {
    fun run(
        hasExisting: Boolean,
        name: String,
        stagingName: String,
        renameExisting: (String) -> Boolean,
        renameTemp: (String) -> Boolean,
        restoreExisting: (String) -> Boolean,
    ): String? {
        if (hasExisting && !renameExisting(stagingName)) {
            if (!restoreExisting(name)) {
                return "could not stage export; original preserved as $name"
            }
            return "could not stage export"
        }
        if (!renameTemp(name)) {
            if (hasExisting && !restoreExisting(name)) {
                return "could not install export; existing copy preserved as $stagingName"
            }
            return "could not install export"
        }
        return null
    }
}

/**
 * Imports SAF trees into app-private `<filesDir>/workspaces/<project>` and
 * exports text back through the same tree. Imported trees are untrusted: names
 * are sanitized, recursion/files/bytes are bounded, and a failed import never
 * touches an existing workspace.
 */
class WorkspaceSafRepository(
    private val context: Context,
    private val root: File = File(context.filesDir, "workspaces"),
) {
    private val importLock = ReentrantLock()

    private val localPrefs by lazy {
        context.getSharedPreferences(LOCAL_PREFS_NAME, Context.MODE_PRIVATE)
    }

    fun projects(): List<File> {
        if (importLock.tryLock()) {
            try {
                recoverInterruptedSwaps()
            } finally {
                importLock.unlock()
            }
        }
        val managed = root.listFiles()
            ?.filter { it.isDirectory && !it.name.startsWith(".") }
            .orEmpty()
        val localPaths = localPrefs.getStringSet(KEY_LOCAL_PATHS, emptySet())
            .orEmpty()
            .map(::File)
            .filter { it.isDirectory && it.canRead() }
        val seen = HashSet<String>()
        return (managed + localPaths)
            .filter { dir ->
                val key = runCatching { dir.canonicalPath }.getOrElse { dir.absolutePath }
                seen.add(key)
            }
            .sortedBy { it.name.lowercase() }
    }

    fun createWorkspace(projectName: String): Result<File> = runCatching {
        val safeName = sanitizeName(projectName) ?: error("invalid project name")
        val target = File(root, safeName)
        if (!target.exists() && !target.mkdirs()) {
            error("could not create $safeName")
        }
        require(target.isDirectory) { "$safeName is not a directory" }
        AragentLog.i(AragentLog.TAG_REPO, "createWorkspace path=${target.absolutePath}")
        target
    }

    fun addLocalProject(rawPath: String): Result<File> = runCatching {
        val trimmed = rawPath.trim()
        require(trimmed.isNotEmpty()) { "Directory path required" }
        val dir = File(trimmed)
        require(dir.exists()) { "Directory does not exist: $trimmed" }
        require(dir.isDirectory) { "Not a directory: $trimmed" }
        require(dir.canRead()) { "Permission denied reading: $trimmed" }
        val canonical = dir.canonicalFile
        require(!isDisallowedPrivateDir(canonical)) {
            "Cannot open internal app storage directory: ${canonical.name}"
        }
        val updated = HashSet(localPrefs.getStringSet(KEY_LOCAL_PATHS, emptySet()).orEmpty())
        updated.add(canonical.absolutePath)
        localPrefs.edit().putStringSet(KEY_LOCAL_PATHS, updated).apply()
        AragentLog.i(AragentLog.TAG_REPO, "addLocalProject path=${canonical.absolutePath}")
        canonical
    }

    fun projectDir(projectName: String): File? =
        sanitizeName(projectName)?.let { name ->
            File(root, name).also { WorkspaceTransaction.recoverInterruptedSwap(it) }
        }

    fun importTree(treeUri: Uri, projectName: String): Result<File> {
        val safeName = sanitizeName(projectName)
            ?: return Result.failure(IllegalArgumentException("invalid project name"))
        importLock.lock()
        try {
            AragentLog.i(AragentLog.TAG_REPO, "importTree start project=$safeName")
            WorkspaceTransaction.recoverInterruptedSwap(File(root, safeName))
            val transaction = WorkspaceTransaction(root, safeName)
            return runCatching {
                val tree = DocumentFile.fromTreeUri(context, treeUri)
                    ?: error("document tree unavailable")
                runCatching {
                    context.contentResolver.takePersistableUriPermission(
                        treeUri,
                        Intent.FLAG_GRANT_READ_URI_PERMISSION,
                    )
                }
                val budget = WorkspaceCopy.Budget()
                val counters = Counters()
                val temp = transaction.start()
                copyDirectory(tree, temp, depth = 0, budget = budget, counters = counters)
                val committed = transaction.commit()
                AragentLog.i(AragentLog.TAG_REPO, "importTree done project=$safeName dir=${committed.name}")
                committed
            }.onFailure {
                AragentLog.e(AragentLog.TAG_REPO, "importTree failed project=$safeName", it)
                transaction.abort()
            }
        } finally {
            importLock.unlock()
        }
    }

    fun exportText(treeUri: Uri, relativePath: String, content: String): Result<Unit> =
        runCatching {
            AragentLog.i(AragentLog.TAG_REPO, "exportText path=$relativePath bytes=${content.length}")
            val tree = DocumentFile.fromTreeUri(context, treeUri)
                ?: error("document tree unavailable")
            val name = sanitizeName(relativePath)
                ?: error("invalid export path")
            val bytes = content.toByteArray(Charsets.UTF_8)
            val tempName = ".$name.tmp-${UUID.randomUUID()}"
            val temp = tree.createFile("text/plain", tempName)
                ?: error("could not create temporary export file")
            var backup: DocumentFile? = null
            try {
                val stream = context.contentResolver.openOutputStream(temp.uri)
                    ?: error("could not open export file")
                stream.use { it.write(bytes) }

                val existing = tree.findFile(name)
                val staging = ".$name.bak-${UUID.randomUUID()}"
                val failure = ExportSwap.run(
                    hasExisting = existing != null,
                    name = name,
                    stagingName = staging,
                    renameExisting = { target ->
                        val renamed = existing?.renameTo(target) == true
                        if (renamed) backup = existing
                        renamed
                    },
                    renameTemp = { target -> temp.renameTo(target) },
                    restoreExisting = { target -> backup?.renameTo(target) ?: true },
                )
                if (failure != null) error(failure)
                runCatching { backup?.delete() }
            } catch (failure: Throwable) {
                runCatching { temp.delete() }
                throw failure
            }
        }

    private fun recoverInterruptedSwaps() {
        val entries = root.listFiles() ?: return
        entries
            .filter { it.isDirectory && it.name.startsWith(IMPORT_PREFIX) }
            .forEach { staleImport -> staleImport.deleteRecursively() }
        entries
            .filter { it.name.startsWith(WorkspaceTransaction.BACKUP_PREFIX) }
            .forEach { backup ->
                val base = backup.name.removePrefix(WorkspaceTransaction.BACKUP_PREFIX)
                if (base.length <= BACKUP_SUFFIX_LENGTH) return@forEach
                val projectName = base.dropLast(BACKUP_SUFFIX_LENGTH)
                if (projectName.isNotBlank()) {
                    WorkspaceTransaction.recoverInterruptedSwap(File(root, projectName))
                }
            }
    }

    private fun isDisallowedPrivateDir(candidate: File): Boolean {
        val candidatePath = candidate.toPath().normalize()
        val workspacesPath = runCatching { root.canonicalFile.toPath().normalize() }.getOrNull()
        if (workspacesPath != null && candidatePath.startsWith(workspacesPath) && candidatePath != workspacesPath) {
            return false
        }
        val privateRoots = listOfNotNull(
            context.dataDir,
            context.filesDir,
            context.cacheDir,
            context.noBackupFilesDir,
        ).mapNotNull { runCatching { it.canonicalFile.toPath().normalize() }.getOrNull() }
        return privateRoots.any { candidatePath == it || candidatePath.startsWith(it) }
    }
    private class Counters {
        var files = 0
        var dirs = 0
    }

    private fun copyDirectory(
        source: DocumentFile,
        destination: File,
        depth: Int,
        budget: WorkspaceCopy.Budget,
        counters: Counters,
    ) {
        if (depth > WorkspaceCopy.MAX_DEPTH) error("workspace nesting is too deep")
        counters.dirs += 1
        if (counters.dirs > WorkspaceCopy.MAX_DIRS) error("workspace has too many directories")
        if (!destination.exists() && !destination.mkdirs()) {
            error("could not create ${destination.name}")
        }
        val seen = mutableSetOf<String>()
        for (child in source.listFiles()) {
            val childName = child.name
            val name = sanitizeEntryName(childName)
                ?: error("invalid entry name: ${childName ?: "<unnamed>"}")
            if (!seen.add(name)) error("duplicate name in ${destination.name}: $name")
            val target = File(destination, name)
            when {
                child.isDirectory -> copyDirectory(child, target, depth + 1, budget, counters)
                child.isFile -> {
                    counters.files += 1
                    if (counters.files > WorkspaceCopy.MAX_FILES) {
                        error("workspace has too many files")
                    }
                    val input = context.contentResolver.openInputStream(child.uri)
                        ?: error("could not read $name")
                    input.use { stream ->
                        FileOutputStream(target).use { output ->
                            WorkspaceCopy.copy(stream, output, budget)
                        }
                    }
                }
                else -> error("unsupported entry type: $name")
            }
        }
    }

    companion object {
        private const val IMPORT_PREFIX = ".import-"
        private const val BACKUP_SUFFIX_LENGTH = 37 // "-" + UUID
        private const val LOCAL_PREFS_NAME = "aragent_local_projects"
        private const val KEY_LOCAL_PATHS = "paths"

        fun sanitizeName(name: String?): String? {
            val cleaned = sanitizeEntryName(name) ?: return null
            if (cleaned.startsWith('.')) return null
            return cleaned
        }

        fun sanitizeEntryName(name: String?): String? {
            val trimmed = name?.trim().orEmpty()
            if (trimmed.isEmpty() || trimmed == "." || trimmed == "..") return null
            if (trimmed.length > 128) return null
            if (trimmed.any { it == '/' || it == '\\' || it == '\u0000' || it.isISOControl() }) {
                return null
            }
            return trimmed
        }
    }
}
