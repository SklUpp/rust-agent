package dev.aragent.core.data.log

import java.io.File
import java.io.FileOutputStream

/** Log producers shown in the in-app log viewer. */
enum class LogSource(val label: String) {
    APP("App"),
    NATIVE("Agent service"),
    ROUTER_SERVICE("Router service"),
    AGENT("Aragent"),
    ROUTER("Router"),
    ;

    /** Absolute path for this source under the app's private files directory. */
    fun file(filesDir: File, logsDir: File): File = when (this) {
        APP -> File(logsDir, AragentLog.APP_LOG_FILE)
        NATIVE -> File(logsDir, NATIVE_LOG_FILE)
        ROUTER_SERVICE -> File(logsDir, ROUTER_SERVICE_LOG_FILE)
        AGENT -> File(logsDir, AGENT_LOG_FILE)
        ROUTER -> File(filesDir, "router/logs/main.log")
    }
}

private const val NATIVE_LOG_FILE = "native.log"
private const val ROUTER_SERVICE_LOG_FILE = "router-svc.log"
private const val AGENT_LOG_FILE = "aragent.log"

/** Severity parsed from a `[LEVEL]` segment; lines without one have `null`. */
enum class LogLevel {
    DEBUG,
    INFO,
    WARN,
    ERROR,
    ;

    companion object {
        // Upstream router writes lower-case, space-padded levels ("[debug ]",
        // "[warn ]") — see LogFormatter in cliproxy internal/logging/global_logger.go:110-154
        // (module cache v8@v8.1.17): level is %-5s after the request id.
        // Local producers write upper-case "[INFO]". Accept both.
        private val pattern = Regex("""\[(DEBUG|INFO|WARN|WARNING|ERROR|FATAL)\s*]""", RegexOption.IGNORE_CASE)

        fun parse(line: String): LogLevel? = pattern.find(line)?.groupValues?.get(1)?.let { raw ->
            when (raw.uppercase()) {
                "FATAL" -> ERROR
                "WARNING" -> WARN
                else -> runCatching { LogLevel.valueOf(raw.uppercase()) }.getOrNull()
            }
        }
    }
}

/** One merged log line, attributed to its producer. */
data class LogEntry(
    val source: LogSource,
    val level: LogLevel?,
    val timestamp: String?,
    val line: String,
)

/**
 * Selection for [LogSnapshotRepository]. Empty [sources] or [levels] means
 * "no filter" (all sources / all levels including unparsable ones).
 */
data class LogFilter(
    val sources: Set<LogSource> = emptySet(),
    val levels: Set<LogLevel> = emptySet(),
    val search: String = "",
    val limit: Int = 500,
)

/**
 * Reads the rotating log files written by the app, `:core:native` services and
 * the Rust runtime so the log viewer can merge and export them.
 *
 * All reads are best-effort: missing or unreadable files yield no entries and
 * never throw. Every file is read from its tail, capped at [TAIL_LINES] lines,
 * so a large router log cannot stall the UI.
 */
class LogSnapshotRepository(
    private val filesDir: File,
    private val logsDir: File = File(filesDir, "logs"),
) {
    /** Newest first, merged across the selected sources. */
    fun recent(filter: LogFilter = LogFilter()): List<LogEntry> {
        val sources = filter.sources.ifEmpty { LogSource.entries.toSet() }
        // Sequence is the chronological read order (oldest rotation first,
        // line order within each file). It is the deterministic tie-break
        // for equal or missing timestamps, so ordering never depends on
        // map/set iteration or sort stability.
        val entries = ArrayList<Pair<LogEntry, Long>>()
        var sequence = 0L
        for (source in sources) {
            val file = source.file(filesDir, logsDir)
            for (line in readSourceLines(file)) {
                if (line.isBlank()) continue
                val level = LogLevel.parse(line)
                if (filter.levels.isNotEmpty() && level !in filter.levels) continue
                if (filter.search.isNotBlank() && !line.contains(filter.search, ignoreCase = true)) continue
                entries += LogEntry(source, level, parseTimestamp(line), line) to sequence++
            }
        }
        return entries
            .sortedWith(
                compareByDescending<Pair<LogEntry, Long>> { timestampKey(it.first.timestamp) }
                    .thenByDescending { it.second },
            )
            .take(filter.limit.coerceAtLeast(1))
            .map { it.first }
    }

    // Upstream router timestamps have second precision ("2006-01-02 15:04:05",
    // cliproxy internal/logging/global_logger.go:110 in module cache v8@v8.1.17)
    // while local producers append ".SSS". Pad the fraction so lexicographic
    // comparison agrees across both within the same second.
    private fun timestampKey(timestamp: String?): String =
        timestamp?.let { if ('.' in it) it else "$it.000" } ?: ""

    /** Newest-first raw lines, ready for a list UI. */
    fun recentLines(filter: LogFilter = LogFilter()): List<String> = recent(filter).map { it.line }

    /** Merged, source-tagged text for sharing; oldest first. */
    fun exportText(filter: LogFilter = LogFilter()): String = recent(filter)
        .asReversed()
        .joinToString("\n") { "[${it.source.label}] ${it.line}" }

    /**
     * Clear every readable log file plus all its rotated segments. Live
     * files are truncated instead of unlinked so writers in other processes
     * keep appending to the same inode.
     */
    fun clear() {
        AragentLog.clearLog()
        for (source in LogSource.entries) {
            val file = source.file(filesDir, logsDir)
            runCatching {
                if (file.isFile) FileOutputStream(file, false).close()
            }
            for (rotated in sourceFiles(file)) {
                if (rotated.path != file.path) runCatching { rotated.delete() }
            }
        }
    }

    /**
     * All segments of one source, oldest first, live file last. Rotated
     * segments are ordered by mtime (name breaks ties deterministically).
     */
    private fun sourceFiles(file: File): List<File> {
        val parent = file.parentFile ?: return listOf(file)
        val rotated = parent.listFiles().orEmpty()
            .filter { it.isFile && it.path != file.path && isRotationOf(it.name, file.name) }
            .sortedWith(compareBy<File> { it.lastModified() }.thenBy { it.name })
        return rotated + file
    }

    /**
     * Rotation naming in the wild for a live file `main.log`:
     * - local producers: `main.log.1` (numeric suffix appended to full name)
     * - upstream lumberjack (cliproxy global_logger.go:244-248, MaxSize 10,
     *   MaxBackups 0 = keep all, Compress false): `main-<timestamp>.log`
     * Compressed `.gz` backups are skipped: they are not plain text lines.
     */
    private fun isRotationOf(name: String, liveName: String): Boolean {
        if (name.startsWith("$liveName.") && name.removePrefix("$liveName.").all { it.isDigit() }) return true
        val stem = liveName.substringBeforeLast('.', liveName)
        val ext = liveName.substringAfterLast('.', "")
        return ext.isNotEmpty() && name.startsWith("$stem-") && name.endsWith(".$ext")
    }

    /**
     * Chronological lines across every rotation of [file], bounded to
     * [TAIL_LINES] total: segments are tail-read newest-first until the
     * budget is spent, then reassembled oldest-first.
     */
    private fun readSourceLines(file: File): List<String> {
        var remaining = TAIL_LINES
        val chunks = ArrayList<List<String>>()
        for (segment in sourceFiles(file).asReversed()) {
            if (remaining <= 0) break
            val lines = readTail(segment, remaining)
            remaining -= lines.size
            if (lines.isNotEmpty()) chunks += lines
        }
        return chunks.asReversed().flatten()
    }

    private fun readTail(file: File, maxLines: Int = TAIL_LINES): List<String> {
        if (!file.isFile || maxLines <= 0) return emptyList()
        return runCatching {
            val tail = ArrayDeque<String>(maxLines)
            file.useLines { lines ->
                for (line in lines) {
                    if (tail.size == maxLines) tail.removeFirst()
                    tail.addLast(line)
                }
            }
            tail.toList()
        }.getOrDefault(emptyList())
    }

    private fun parseTimestamp(line: String): String? =
        TIMESTAMP_PATTERN.find(line)?.groupValues?.get(1)

    private companion object {
        const val TAIL_LINES = 4000
        // Upstream LogFormatter (cliproxy internal/logging/global_logger.go:110,
        // module cache v8@v8.1.17) renders "[2006-01-02 15:04:05]" — no
        // fractional seconds. Local producers (AragentLog, NativeLog) append
        // ".SSS", so the fraction is optional here.
        val TIMESTAMP_PATTERN = Regex("""^\[(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}(?:\.\d+)?)]""")
    }
}
