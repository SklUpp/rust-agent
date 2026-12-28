package dev.aragent.agent

import android.content.Context
import android.os.Build
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

private const val EXPORT_TTL_MS = 24L * 60L * 60L * 1_000L
private const val ARCHIVE_SUFFIX = ".jsonl.gz"

internal fun publishExport(tempZip: File, target: File) {
    if (target.exists()) target.delete()
    if (!tempZip.renameTo(target)) {
        tempZip.copyTo(target, overwrite = true)
        tempZip.delete()
    }
}

internal fun pruneOldExports(filesDir: File, nowMs: Long) {
    val exportsDir = File(filesDir, "logs/exports")
    val cutoff = nowMs - EXPORT_TTL_MS
    runCatching {
        exportsDir.listFiles()?.forEach { file ->
            if (file.isFile && file.lastModified() < cutoff) file.delete()
        }
    }
}

internal fun formatTimestamp(epochMs: Long): String =
    SimpleDateFormat("yyyyMMdd-HHmmss", Locale.US).apply {
        timeZone = TimeZone.getDefault()
    }.format(Date(epochMs))

internal fun packageVersionInfo(context: Context): Pair<String, Long> {
    val info = runCatching {
        @Suppress("DEPRECATION")
        context.packageManager.getPackageInfo(context.packageName, 0)
    }.getOrNull()
    val versionName = info?.versionName ?: "unknown"
    val versionCode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
        info?.longVersionCode ?: 0L
    } else {
        @Suppress("DEPRECATION")
        (info?.versionCode ?: 0).toLong()
    }
    return versionName to versionCode
}

internal fun newestArchives(archiveDir: File, perStream: Int): List<File> {
    val files = archiveDir.listFiles { file ->
        file.isFile && file.name.endsWith(ARCHIVE_SUFFIX) && !file.name.startsWith(".")
    } ?: return emptyList()
    return files.groupBy { file ->
        val base = file.name.removeSuffix(ARCHIVE_SUFFIX)
        if (base.contains('.')) base.substringBeforeLast('.') else base
    }.values.flatMap { streamFiles ->
        streamFiles.sortedWith(
            compareByDescending<File> { it.lastModified() }.thenByDescending { it.name },
        ).take(perStream)
    }.sortedBy { it.name }
}
