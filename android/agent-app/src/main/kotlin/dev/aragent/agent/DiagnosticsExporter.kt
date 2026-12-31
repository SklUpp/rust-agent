@file:Suppress("TooGenericExceptionCaught")

package dev.aragent.agent

import android.content.ClipData
import android.content.Context
import android.content.Intent
import androidx.core.content.FileProvider
import dev.aragent.core.diagnostics.DiagLog
import java.io.BufferedOutputStream
import java.io.File
import java.io.FileOutputStream
import java.util.zip.ZipOutputStream
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext


/**
 * Builds the diagnostics `.zip` shared through [FileProvider] and owns
 * the log-storage maintenance helpers used by the diagnostics screen.
 *
 * All public entry points that touch disk run on [Dispatchers.IO]; the
 * timeline merge is a pure function so it can be unit-tested on the JVM.
 */
object DiagnosticsExporter {
    suspend fun export(context: Context, activeModel: String? = null): File? =
        withContext(Dispatchers.IO) {
            val app = context.applicationContext
            val filesDir = app.filesDir
            val logsDir = File(filesDir, "logs")
            val exportsDir = File(logsDir, "exports").apply { mkdirs() }
            val now = System.currentTimeMillis()
            pruneOldExports(filesDir, now)
            val stamp = formatTimestamp(now)
            val target = File(exportsDir, "aragent-diag-$stamp.zip")
            val tempZip = File(exportsDir, ".aragent-diag-$stamp.zip.tmp")
            try {
                DiagLog.flush()
                ZipOutputStream(BufferedOutputStream(FileOutputStream(tempZip))).use { zip ->
                    writeExportZip(zip, app, filesDir, stamp, activeModel)
                }
                publishExport(tempZip, target)
                DiagLog.i(
                    "exporter",
                    "export_completed",
                    "diagnostics export written",
                    mapOf("file" to target.name, "sizeBytes" to target.length()),
                )
                target
            } catch (cancelled: CancellationException) {
                tempZip.delete()
                throw cancelled
            } catch (error: Throwable) {
                tempZip.delete()
                DiagLog.w(
                    "exporter",
                    "export_failed",
                    "diagnostics export failed",
                    mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
                    error,
                )
                null
            }
        }

    fun shareIntent(context: Context, zip: File): Intent {
        val uri = FileProvider.getUriForFile(
            context,
            "${context.packageName}.fileprovider",
            zip,
        )
        return Intent(Intent.ACTION_SEND).apply {
            type = "application/zip"
            putExtra(Intent.EXTRA_STREAM, uri)
            clipData = ClipData.newRawUri("", uri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
    }

    suspend fun clearLogs(context: Context): Boolean = withContext(Dispatchers.IO) {
        try {
            DiagLog.flush()
            DiagLog.clearFlightRecorder()
            clearLogStorage(context.applicationContext.filesDir)
            DiagLog.i("exporter", "logs_cleared", "log storage cleared")
            true
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            DiagLog.w(
                "exporter",
                "clear_logs_failed",
                "log storage clear failed",
                mapOf("err" to error.javaClass.simpleName, "msg" to error.message.orEmpty()),
                error,
            )
            false
        }
    }

    /**
     * Deletes the contents of every log directory under [filesDir]:
     * `logs/{current,archive,exports,crashes}` plus `router/logs`
     * (matching the path [writeExportZip] reads router logs from).
     * The Rust writer reopens a missing current path on next write.
     * Pure file helper so JVM tests can exercise it without a Context.
     */
    internal fun clearLogStorage(filesDir: File) {
        val logsDir = File(filesDir, "logs")
        val dirs = listOf(
            File(logsDir, "current"),
            File(logsDir, "archive"),
            File(logsDir, "exports"),
            File(logsDir, "crashes"),
            File(filesDir, "router/logs"),
        )
        dirs.forEach { dir ->
            dir.listFiles()?.forEach { child ->
                if (child.isDirectory) child.deleteRecursively() else child.delete()
            }
        }
    }

    fun totalLogsBytes(filesDir: File): Long {
        val logsDir = File(filesDir, "logs")
        // Quota excludes crashes/ and exports/; crashesCount reports crashes separately.
        return listOf("current", "archive").sumOf { sub ->
            File(logsDir, sub).walkTopDown()
                .filter { it.isFile }
                .sumOf { it.length() }
        }
    }

    fun crashesCount(filesDir: File): Int {
        val crashesDir = File(filesDir, "logs/crashes")
        return crashesDir.listFiles()?.count { it.isFile && !it.name.endsWith(".tmp") } ?: 0
    }
}

/**
 * Chronological merge of NDJSON streams into [out], ordered by `ts`
 * then `mono`. Numeric fields are prefix-scanned from each raw line
 * (no JSON dependency); malformed lines without a numeric `ts` are
 * skipped. Ties keep input order.
 */
internal fun mergeTimeline(inputs: List<File>, out: Appendable) {
    data class Entry(val ts: Long, val mono: Long, val seq: Int, val line: String)
    val entries = ArrayList<Entry>()
    var seq = 0
    inputs.forEach { file ->
        if (!file.isFile) return@forEach
        runCatching {
            file.forEachLine { raw ->
                val line = raw.trim()
                if (line.isEmpty()) return@forEachLine
                val ts = extractNumericField(line, "ts") ?: return@forEachLine
                val mono = extractNumericField(line, "mono") ?: 0L
                entries.add(Entry(ts, mono, seq++, line))
            }
        }
    }
    entries.sortWith(compareBy<Entry>({ it.ts }, { it.mono }, { it.seq }))
    entries.forEach { entry ->
        out.append(entry.line).append('\n')
    }
}

private fun extractNumericField(line: String, key: String): Long? {
    val marker = "\"$key\":"
    val index = line.indexOf(marker)
    return if (index < 0) {
        null
    } else {
        var cursor = index + marker.length
        while (cursor < line.length && line[cursor].isWhitespace()) cursor++
        val start = cursor
        if (cursor < line.length && line[cursor] == '-') cursor++
        while (cursor < line.length && line[cursor].isDigit()) cursor++
        if (cursor == start || (cursor == start + 1 && line[start] == '-')) {
            null
        } else {
            line.substring(start, cursor).toLongOrNull()
        }
    }
}
