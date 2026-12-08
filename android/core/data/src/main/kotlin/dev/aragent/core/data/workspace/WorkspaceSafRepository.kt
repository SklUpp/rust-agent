package dev.aragent.core.data.workspace

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.documentfile.provider.DocumentFile
import java.io.File
import java.io.FileOutputStream
import java.util.UUID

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

    fun projects(): List<File> =
        root.listFiles()
            ?.filter { it.isDirectory && !it.name.startsWith(".") }
            ?.sortedBy { it.name }
            .orEmpty()

    fun projectDir(projectName: String): File? =
        sanitizeName(projectName)?.let { File(root, it) }

    fun importTree(treeUri: Uri, projectName: String): Result<File> {
        val safeName = sanitizeName(projectName)
            ?: return Result.failure(IllegalArgumentException("invalid project name"))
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
            transaction.commit()
        }.onFailure {
            transaction.abort()
        }
    }

    fun exportText(treeUri: Uri, relativePath: String, content: String): Result<Unit> =
        runCatching {
            val tree = DocumentFile.fromTreeUri(context, treeUri)
                ?: error("document tree unavailable")
            val name = sanitizeName(relativePath)
                ?: error("invalid export path")
            val bytes = content.toByteArray(Charsets.UTF_8)
            val tempName = ".$name.tmp-${UUID.randomUUID()}"
            val temp = tree.createFile("text/plain", tempName)
                ?: error("could not create temporary export file")
            try {
                val stream = context.contentResolver.openOutputStream(temp.uri)
                    ?: error("could not open export file")
                stream.use { it.write(bytes) }

                var backup: DocumentFile? = null
                tree.findFile(name)?.let { existing ->
                    val backupName = ".$name.bak-${UUID.randomUUID()}"
                    if (!existing.renameTo(backupName)) error("could not stage existing export")
                    backup = tree.findFile(backupName)
                        ?: error("could not locate staged export")
                }
                if (!temp.renameTo(name)) {
                    backup?.renameTo(name)
                    error("could not install export")
                }
                backup?.delete()
            } catch (failure: Throwable) {
                runCatching { temp.delete() }
                throw failure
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
            val childName = child.name ?: continue
            val name = sanitizeName(childName) ?: continue
            if (!seen.add(name)) error("duplicate name in ${destination.name}")
            val target = File(destination, name)
            if (child.isDirectory) {
                copyDirectory(child, target, depth + 1, budget, counters)
                continue
            }
            if (!child.isFile) continue
            counters.files += 1
            if (counters.files > WorkspaceCopy.MAX_FILES) error("workspace has too many files")
            val input = context.contentResolver.openInputStream(child.uri)
                ?: error("could not read ${child.name}")
            input.use { stream ->
                FileOutputStream(target).use { output ->
                    WorkspaceCopy.copy(stream, output, budget)
                }
            }
        }
    }

    companion object {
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
