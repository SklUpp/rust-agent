package dev.aragent.core.data.workspace

import java.io.InputStream
import java.io.OutputStream
import java.util.UUID

/** Shared import limits and stream copy with mid-stream byte enforcement. */
internal object WorkspaceCopy {
    const val MAX_BYTES = 256L * 1024 * 1024
    const val MAX_FILES = 10_000
    const val MAX_DIRS = 4_096
    const val MAX_DEPTH = 32

    class Budget(private val maxBytes: Long = MAX_BYTES) {
        var copied: Long = 0
            private set

        fun add(count: Long) {
            copied += count
            if (copied > maxBytes) error("workspace is too large")
        }
    }

    /** Copies until EOF, aborting as soon as the budget is exceeded. */
    fun copy(input: InputStream, output: OutputStream, budget: Budget): Long {
        val buffer = ByteArray(64 * 1024)
        var total = 0L
        while (true) {
            val read = input.read(buffer)
            if (read < 0) break
            budget.add(read.toLong())
            output.write(buffer, 0, read)
            total += read
        }
        return total
    }
}

/**
 * Two-phase replacement for an imported workspace. A failed import deletes
 * only [temp]; an existing destination is never removed on failure.
 */
internal class WorkspaceTransaction(
    private val root: java.io.File,
    private val name: String,
    private val rename: (java.io.File, java.io.File) -> Boolean = { from, to -> from.renameTo(to) },
) {

    val destination: java.io.File = java.io.File(root, name)
    val temp: java.io.File = java.io.File(root, ".import-$name-${UUID.randomUUID()}")

    fun start(): java.io.File {
        if (!root.exists() && !root.mkdirs()) error("could not create workspace root")
        if (!temp.mkdirs()) error("could not create import directory")
        return temp
    }

    fun commit(): java.io.File {
        if (!destination.exists()) {
            if (!rename(temp, destination)) error("could not install workspace")
            return destination
        }
        val backup = java.io.File(root, ".backup-$name-${UUID.randomUUID()}")
        if (!rename(destination, backup)) error("could not stage existing workspace")
        if (!rename(temp, destination)) {
            if (!rename(backup, destination)) {
                error("could not install workspace; previous copy preserved at ${backup.absolutePath}")
            }
            error("could not install workspace")
        }
        backup.deleteRecursively()
        return destination
    }

    fun abort() {
        temp.deleteRecursively()
    }

    companion object {
        const val BACKUP_PREFIX = ".backup-"

        /**
         * After a process death between destination->backup and temp->destination,
         * the destination is absent but a backup survives. Restore the newest one.
         * Returns false when there is nothing to recover or the rename fails; a
         * failed backup is left untouched for manual/next-launch recovery.
         */
        fun recoverInterruptedSwap(destination: java.io.File): Boolean {
            if (destination.exists()) return false
            val parent = destination.parentFile ?: return false
            val prefix = "$BACKUP_PREFIX${destination.name}-"
            val newest = parent.listFiles()
                ?.filter { it.isDirectory && it.name.startsWith(prefix) }
                ?.maxByOrNull { it.lastModified() }
                ?: return false
            return newest.renameTo(destination)
        }
    }
}
