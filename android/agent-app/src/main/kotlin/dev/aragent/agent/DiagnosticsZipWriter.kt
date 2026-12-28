package dev.aragent.agent

import android.app.ActivityManager
import android.content.Context
import android.hardware.display.DisplayManager
import android.os.Build
import android.view.Display
import dev.aragent.core.diagnostics.DiagLog
import dev.aragent.core.diagnostics.LogRedactor
import java.io.File
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import kotlinx.coroutines.flow.first
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject

private const val ARCHIVES_PER_STREAM = 2
private const val BYTES_PER_MB = 1024L * 1024L
private const val SESSION_SNIPPET_MAX = 64

internal suspend fun writeExportZip(
    zip: ZipOutputStream,
    context: Context,
    filesDir: File,
    stamp: String,
    activeModel: String?,
) {
    val logsDir = File(filesDir, "logs")
    val exportsDir = File(logsDir, "exports")
    val meta = buildMetaJson(context, activeModel)
    addBytes(zip, "meta.json", meta.toString().toByteArray(Charsets.UTF_8))
    addFlightRecorder(zip, exportsDir, stamp)
    addCrashes(zip, File(logsDir, "crashes"))
    addCurrentAndMerged(zip, File(logsDir, "current"))
    addArchives(zip, File(logsDir, "archive"))
    addRouterLogs(zip, File(filesDir, "router/logs"), filesDir)
}

private fun addFlightRecorder(zip: ZipOutputStream, exportsDir: File, stamp: String) {
    val flightFile = File(exportsDir, ".flight-$stamp.jsonl")
    val flightCount = runCatching { DiagLog.dumpFlightRecorderTo(flightFile) }
        .getOrElse { error ->
            DiagLog.w(
                "exporter",
                "flight_dump_failed",
                "flight recorder dump failed",
                mapOf("err" to error.javaClass.simpleName),
                error,
            )
            0
        }
    if (flightFile.isFile && (flightCount > 0 || flightFile.length() > 0L)) {
        addFile(zip, flightFile, "flight-recorder.jsonl")
    }
    flightFile.delete()
}

private fun addCrashes(zip: ZipOutputStream, crashesDir: File) {
    crashesDir.listFiles()
        ?.filter { it.isFile && !it.name.endsWith(".tmp") }
        ?.sortedBy { it.name }
        ?.forEach { file -> addFile(zip, file, "crashes/${file.name}") }
}

private fun addCurrentAndMerged(zip: ZipOutputStream, currentDir: File) {
    val currentFiles = currentDir.listFiles { file ->
        file.isFile && file.name.endsWith(".jsonl")
    }?.sortedBy { it.name }.orEmpty()
    currentFiles.forEach { file -> addFile(zip, file, "current/${file.name}") }
    val merged = StringBuilder()
    mergeTimeline(currentFiles, merged)
    addBytes(zip, "merged-timeline.jsonl", merged.toString().toByteArray(Charsets.UTF_8))
}

private fun addArchives(zip: ZipOutputStream, archiveDir: File) {
    newestArchives(archiveDir, ARCHIVES_PER_STREAM).forEach { file ->
        addFile(zip, file, "archive/${file.name}")
    }
}

private fun addRouterLogs(zip: ZipOutputStream, routerLogsDir: File, filesDir: File) {
    routerLogsDir.listFiles()
        ?.filter { it.isFile && it.name.startsWith("main.log") }
        ?.sortedBy { it.name }
        ?.forEach { file ->
            val redacted = StringBuilder()
            runCatching {
                file.forEachLine { line ->
                    redacted.append(LogRedactor.redact(line, filesDir.absolutePath)).append('\n')
                }
            }.onFailure { error ->
                DiagLog.w(
                    "exporter",
                    "router_log_read_failed",
                    "router log read failed",
                    mapOf("name" to file.name, "err" to error.javaClass.simpleName),
                    error,
                )
            }
            addBytes(zip, "router/${file.name}", redacted.toString().toByteArray(Charsets.UTF_8))
        }
}


private suspend fun buildMetaJson(context: Context, activeModel: String?): JsonObject {
    val (versionName, versionCode) = packageVersionInfo(context)
    val memInfo = ActivityManager.MemoryInfo().also { info ->
        runCatching {
            context.getSystemService(ActivityManager::class.java)?.getMemoryInfo(info)
        }
    }
    val pssKb = ProcessDiagnostics.samplePssKb(context)
    val preferences = AgentPreferences(context)
    val verboseUntil = preferences.verboseUntilEpochMs()
    val lastSessionId = preferences.lastOpenedSessionId()
    val routerKeyNames = runCatching {
        preferences.routerKeysStore.data.first().asMap().keys.map { it.name }.sorted()
    }.getOrDefault(emptyList())
    return buildJsonObject {
        putJsonObject("device") {
            put("manufacturer", Build.MANUFACTURER)
            put("model", Build.MODEL)
        }
        put("sdk", Build.VERSION.SDK_INT)
        put(
            "refreshRate",
            runCatching {
                context.getSystemService(DisplayManager::class.java)
                    ?.getDisplay(Display.DEFAULT_DISPLAY)?.refreshRate
            }.getOrNull() ?: 0f,
        )
        putJsonObject("build") {
            put("sha", "unknown")
            put("versionName", versionName)
            put("versionCode", versionCode)
        }
        put("ramTotalMb", memInfo.totalMem / BYTES_PER_MB)
        put("activeModel", activeModel?.takeIf { it.isNotBlank() } ?: "unknown")
        put("droppedRecords", DiagLog.dropped)
        putJsonObject("pssKb") {
            pssKb.forEach { (process, pss) -> put(process, pss) }
        }
        putJsonObject("settings") {
            put("verboseUntilEpochMs", verboseUntil)
            put(
                "lastSessionId",
                LogRedactor.snippet(
                    LogRedactor.redact(lastSessionId.orEmpty()),
                    SESSION_SNIPPET_MAX,
                ),
            )
            putJsonObject("routerKeys") {
                routerKeyNames.forEach { key -> put(key, "<redacted>") }
            }
        }
    }
}

private fun addFile(zip: ZipOutputStream, file: File, entryName: String) {
    if (!file.isFile) return
    runCatching {
        zip.putNextEntry(ZipEntry(entryName))
        file.inputStream().use { input -> input.copyTo(zip) }
        zip.closeEntry()
    }.onFailure { error ->
        DiagLog.w(
            "exporter",
            "zip_entry_failed",
            "failed to add file to export",
            mapOf("entry" to entryName, "err" to error.javaClass.simpleName),
            error,
        )
        runCatching { zip.closeEntry() }
    }
}

private fun addBytes(zip: ZipOutputStream, entryName: String, bytes: ByteArray) {
    zip.putNextEntry(ZipEntry(entryName))
    zip.write(bytes)
    zip.closeEntry()
}
