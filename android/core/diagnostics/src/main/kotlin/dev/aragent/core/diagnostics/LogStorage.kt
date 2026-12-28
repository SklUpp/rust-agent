package dev.aragent.core.diagnostics

import java.io.BufferedOutputStream
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.util.zip.GZIPOutputStream

/**
 * File layout and retention for one process stream: the current NDJSON file,
 * gzipped rotation archives, the global `logs/` quota and crash-file
 * retention. All methods except [prepare] run on the writer thread; crash
 * writes run synchronously on the crashing thread.
 */
@Suppress("TooManyFunctions")
internal class LogStorage(
    logsDir: File,
    private val proc: DiagProc,
    private val procCapBytes: Long = proc.bytesCap,
    private val totalQuotaBytes: Long = DEFAULT_TOTAL_QUOTA_BYTES,
    private val maxArchivesPerStream: Int = DEFAULT_MAX_ARCHIVES,
    private val maxCrashFiles: Int = DEFAULT_MAX_CRASH_FILES,
) {
    private val rootDir = logsDir
    private val currentDir = File(logsDir, "current")
    private val archiveDir = File(logsDir, "archive")
    private val crashesDir = File(logsDir, "crashes")
    private val currentFile = File(currentDir, "${proc.stream}.jsonl")
    private val crashLock = Any()

    /** Creates directories and runs the lazy init-time retention passes. */
    fun prepare() {
        runCatching {
            currentDir.mkdirs()
            archiveDir.mkdirs()
            crashesDir.mkdirs()
        }
        pruneStaleTemps()
        pruneArchivesPerStream()
        pruneQuota()
        synchronized(crashLock) { pruneCrashes() }
    }

    /**
     * Deletes this stream's stale temp files (`.gz.tmp` partial compressions
     * and `.jsonl.part` rotation leftovers older than [STALE_TEMP_MS]).
     * Other processes' temps are never touched: names carry the stream.
     */
    private fun pruneStaleTemps() {
        val cutoff = System.currentTimeMillis() - STALE_TEMP_MS
        val prefix = "${proc.stream}."
        for (file in archiveDir.listFiles().orEmpty()) {
            if (!file.isFile || !file.name.startsWith(prefix)) continue
            if ((file.name.endsWith(TMP_SUFFIX) || file.name.endsWith(PENDING_SUFFIX)) &&
                file.lastModified() < cutoff
            ) {
                runCatching { file.delete() }
            }
        }
    }

    /** Appends one batch, rotating at [procCapBytes] before or after the write. */
    fun appendBatch(batch: List<String>) {
        if (batch.isEmpty()) return
        try {
            if (currentFile.isFile && currentFile.length() >= procCapBytes) rotate()
            currentDir.mkdirs()
            FileOutputStream(currentFile, true).bufferedWriter(Charsets.UTF_8).use { writer ->
                for (line in batch) {
                    writer.write(line)
                    writer.write("\n")
                }
            }
            if (currentFile.isFile && currentFile.length() >= procCapBytes) rotate()
        } catch (_: Exception) {
            // Storage full or revoked: keep the writer alive; the next
            // successful rotation prunes archives back under quota.
        }
    }

    /** Removes `.gz` archives beyond [maxArchivesPerStream] for every stream. */
    fun pruneArchivesPerStream() {
        val grouped = HashMap<String, MutableList<Pair<Int, File>>>()
        archiveDir.listFiles()
            ?.filter { it.isFile }
            ?.forEach { file ->
                val parsed = archiveIndex(file) ?: return@forEach
                grouped.getOrPut(parsed.first) { ArrayList() }.add(parsed.second to file)
            }
        for (entries in grouped.values) {
            if (entries.size > maxArchivesPerStream) {
                entries.sortByDescending { it.first }
                entries.drop(maxArchivesPerStream.coerceAtLeast(0))
                    .forEach { runCatching { it.second.delete() } }
            }
        }
    }

    /**
     * Deletes the oldest archives under `logs/archive/` until the `logs/`
     * footprint (excluding `crashes/` and `exports/`) fits [totalQuotaBytes].
     */
    fun pruneQuota() {
        val archives = ArrayList<File>()
        var total = totalLogsBytes(logsDir = rootDir, archives = archives, inArchive = false)
        if (total <= totalQuotaBytes) return
        archives.sortWith(compareBy<File> { it.lastModified() }.thenBy { it.name })
        for (archive in archives) {
            if (total <= totalQuotaBytes) break
            val size = archive.length()
            if (runCatching { archive.delete() }.getOrDefault(false)) {
                total -= size
            }
        }
    }

    /** Keeps only the newest [maxCrashFiles] files in `logs/crashes/`. */
    fun pruneCrashes() {
        val files = crashesDir.listFiles()?.filter { it.isFile } ?: return
        if (files.size <= maxCrashFiles) return
        val sorted = files.sortedWith(
            compareByDescending<File> { it.lastModified() }.thenByDescending { it.name },
        )
        val keep = maxCrashFiles.coerceAtLeast(0)
        for (i in keep until sorted.size) {
            runCatching { sorted[i].delete() }
        }
    }

    /** Synchronously writes a crash file (crash path may not use the queue). */
    fun writeCrash(fileName: String, content: String): File? = synchronized(crashLock) {
        runCatching {
            crashesDir.mkdirs()
            val file = File(crashesDir, fileName)
            val tmp = File(crashesDir, "$fileName$TMP_SUFFIX")
            tmp.writeText(content, Charsets.UTF_8)
            check(tmp.renameTo(file)) { "crash rename failed" }
            pruneCrashes()
            file
        }.getOrNull()
    }

    private fun rotate() {
        if (!currentFile.isFile) return
        runCatching { archiveDir.mkdirs() }
        if (!archiveDir.isDirectory) return
        val index = nextArchiveIndex()
        val pending = File(archiveDir, "${proc.stream}.$index$PENDING_SUFFIX")
        val target = File(archiveDir, "${proc.stream}.$index$ARCHIVE_SUFFIX")
        val moved = currentFile.renameTo(pending) ||
            runCatching {
                currentFile.copyTo(pending, overwrite = true)
                currentFile.delete()
            }.getOrDefault(false)
        if (moved && pending.isFile) {
            // Compress to a temp name and publish atomically: other
            // processes and the exporter only ever see complete archives.
            val tmp = File(archiveDir, target.name + TMP_SUFFIX)
            val compressed = runCatching {
                FileInputStream(pending).use { input ->
                    GZIPOutputStream(BufferedOutputStream(FileOutputStream(tmp))).use { gzip ->
                        input.copyTo(gzip)
                    }
                }
                check(tmp.renameTo(target)) { "archive rename failed" }
            }.isSuccess
            if (compressed) {
                runCatching { pending.delete() }
            } else {
                // Never lose the rotated segment: put it back as current.
                // If the restore rename fails the .part file stays in place
                // for the next rotation retry — data is never deleted here.
                runCatching { tmp.delete() }
                runCatching { pending.renameTo(currentFile) }
            }
        } else {
            runCatching { pending.delete() }
        }
        pruneArchivesPerStream()
        pruneQuota()
    }

    private fun nextArchiveIndex(): Int {
        val prefix = "${proc.stream}."
        var max = 0
        for (file in archiveDir.listFiles().orEmpty()) {
            if (!file.isFile || !file.name.startsWith(prefix) || !file.name.endsWith(ARCHIVE_SUFFIX)) continue
            val index = file.name.substring(prefix.length, file.name.length - ARCHIVE_SUFFIX.length).toIntOrNull()
            if (index != null && index > max) max = index
        }
        return max + 1
    }

    private fun archiveIndex(file: File): Pair<String, Int>? {
        val base = file.name.takeIf { it.endsWith(ARCHIVE_SUFFIX) }?.removeSuffix(ARCHIVE_SUFFIX) ?: return null
        val dot = base.lastIndexOf('.')
        val index = if (dot > 0 && dot < base.length - 1) base.substring(dot + 1).toIntOrNull() else null
        return if (index == null) null else base.substring(0, dot) to index
    }

    private fun totalLogsBytes(logsDir: File, archives: MutableList<File>, inArchive: Boolean): Long {
        var sum = 0L
        val children = logsDir.listFiles() ?: return 0L
        for (child in children) {
            if (child.isDirectory) {
                if (child.name == "crashes" || child.name == "exports") continue
                val childInArchive = inArchive || child.absoluteFile == archiveDir.absoluteFile
                sum += totalLogsBytes(logsDir = child, archives = archives, inArchive = childInArchive)
            } else if (child.isFile) {
                sum += child.length()
                val isArchiveCandidate = child.name.endsWith(ARCHIVE_SUFFIX) ||
                    child.name.endsWith(ARCHIVE_SUFFIX + TMP_SUFFIX) ||
                    child.name.endsWith(PENDING_SUFFIX)
                if (inArchive && isArchiveCandidate) {
                    archives.add(child)
                }
            }
        }
        return sum
    }

    companion object {
        const val DEFAULT_TOTAL_QUOTA_BYTES = 20L * 1024L * 1024L
        const val DEFAULT_MAX_ARCHIVES = 4
        const val DEFAULT_MAX_CRASH_FILES = 20
        const val ARCHIVE_SUFFIX = ".jsonl.gz"
        private const val PENDING_SUFFIX = ".jsonl.part"
        private const val TMP_SUFFIX = ".tmp"
        private const val STALE_TEMP_MS = 60L * 60L * 1000L
    }
}
