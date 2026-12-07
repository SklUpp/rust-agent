package dev.aragent.core.data.workspace

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.documentfile.provider.DocumentFile
import java.io.File
import java.io.FileOutputStream

/**
 * Imports SAF trees into app-private `<filesDir>/workspaces/<project>` and
 * exports text back through the same tree. Imported trees are untrusted: names
 * are sanitized, recursion depth/files/bytes are bounded, and no exec/symlink
 * semantics survive the copy.
 */
class WorkspaceSafRepository(
    private val context: Context,
    private val root: File = File(context.filesDir, "workspaces"),
) {

    fun projects(): List<File> =
        root.listFiles()?.filter { it.isDirectory }?.sortedBy { it.name }.orEmpty()

    fun projectDir(projectName: String): File? =
        sanitizeName(projectName)?.let { File(root, it) }

    fun importTree(treeUri: Uri, projectName: String): Result<File> {
        val safeName = sanitizeName(projectName)
            ?: return Result.failure(IllegalArgumentException("invalid project name"))
        val destination = File(root, safeName)
        return runCatching {
            val tree = DocumentFile.fromTreeUri(context, treeUri)
                ?: error("document tree unavailable")
            runCatching {
                context.contentResolver.takePersistableUriPermission(
                    treeUri,
                    Intent.FLAG_GRANT_READ_URI_PERMISSION,
                )
            }
            var files = 0
            var bytes = 0L
            copyDirectory(tree, destination, depth = 0) { size ->
                files += 1
                if (files > MAX_FILES) error("workspace has too many files")
                bytes += size
                if (bytes > MAX_BYTES) error("workspace is too large")
            }
            destination
        }.onFailure {
            destination.deleteRecursively()
        }
    }

    fun exportText(treeUri: Uri, relativePath: String, content: String): Result<Unit> =
        runCatching {
            val tree = DocumentFile.fromTreeUri(context, treeUri)
                ?: error("document tree unavailable")
            val name = sanitizeName(relativePath)
                ?: error("invalid export path")
            val target = tree.findFile(name) ?: tree.createFile("text/plain", name)
            ?: error("could not create export file")
            val stream = context.contentResolver.openOutputStream(target.uri, "wt")
                ?: error("could not open export file")
            stream.use { it.write(content.toByteArray(Charsets.UTF_8)) }
        }

    private fun copyDirectory(
        source: DocumentFile,
        destination: File,
        depth: Int,
        onFile: (Long) -> Unit,
    ) {
        if (depth > MAX_DEPTH) error("workspace nesting is too deep")
        if (!destination.exists() && !destination.mkdirs()) {
            error("could not create ${destination.name}")
        }
        for (child in source.listFiles()) {
            val childName = child.name ?: continue
            val name = sanitizeName(childName) ?: continue
            val target = File(destination, name)
            if (child.isDirectory) {
                copyDirectory(child, target, depth + 1, onFile)
                continue
            }
            if (!child.isFile) continue
            val knownLength = child.length()
            if (knownLength > MAX_BYTES) error("file is too large")
            val input = context.contentResolver.openInputStream(child.uri) ?: continue
            val copied = input.use { stream ->
                FileOutputStream(target).use { output -> stream.copyTo(output) }
            }
            onFile(copied)
        }
    }

    companion object {
        const val MAX_BYTES = 256L * 1024 * 1024
        const val MAX_FILES = 10_000
        const val MAX_DEPTH = 32

        /** Rejects traversal, separators and control characters. */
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
