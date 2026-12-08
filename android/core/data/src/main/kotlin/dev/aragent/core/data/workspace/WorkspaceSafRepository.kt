package dev.aragent.core.data.workspace

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.documentfile.provider.DocumentFile
import dev.aragent.core.data.log.AragentLog
import java.io.File
import java.io.FileOutputStream
import java.util.UUID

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

    fun projects(): List<File> {
        recoverInterruptedSwaps()
        return root.listFiles()
            ?.filter { it.isDirectory && !it.name.startsWith(".") }
            ?.sortedBy { it.name }
            .orEmpty()
    }

    fun projectDir(projectName: String): File? =
        sanitizeName(projectName)?.let { name ->
            File(root, name).also { WorkspaceTransaction.recoverInterruptedSwap(it) }
        }

    fun importTree(treeUri: Uri, projectName: String): Result<File> {
        val safeName = sanitizeName(projectName)
            ?: return Result.failure(IllegalArgumentException("invalid project name"))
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
        root.listFiles()
            ?.filter { it.name.startsWith(WorkspaceTransaction.BACKUP_PREFIX) }
            ?.forEach { backup ->
                val base = backup.name.removePrefix(WorkspaceTransaction.BACKUP_PREFIX)
                if (base.length <= BACKUP_SUFFIX_LENGTH) return@forEach
                val projectName = base.dropLast(BACKUP_SUFFIX_LENGTH)
                if (projectName.isNotBlank()) {
                    WorkspaceTransaction.recoverInterruptedSwap(File(root, projectName))
                }
            }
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
            val name = sanitizeName(childName)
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
        private const val BACKUP_SUFFIX_LENGTH = 37 // "-" + UUID

        fun sanitizeName(name: String?): String? {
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
