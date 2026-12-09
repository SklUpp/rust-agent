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
private const val ROTATED_SUFFIX = ".1"

/** Severity parsed from a `[LEVEL]` segment; lines without one have `null`. */
enum class LogLevel {
    DEBUG,
    INFO,
    WARN,
    ERROR,
    ;

    companion object {
        private val pattern = Regex("""\[(DEBUG|INFO|WARN|ERROR|FATAL)]""")

        fun parse(line: String): LogLevel? = pattern.find(line)?.groupValues?.get(1)?.let { raw ->
            if (raw == "FATAL") ERROR else runCatching { valueOf(raw) }.getOrNull()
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
        val entries = ArrayList<LogEntry>()
        for (source in sources) {
            val file = source.file(filesDir, logsDir)
            for (line in readTail(File(file.path + ROTATED_SUFFIX)) + readTail(file)) {
                if (line.isBlank()) continue
                val level = LogLevel.parse(line)
                if (filter.levels.isNotEmpty() && level !in filter.levels) continue
                if (filter.search.isNotBlank() && !line.contains(filter.search, ignoreCase = true)) continue
                entries += LogEntry(source, level, parseTimestamp(line), line)
            }
        }
        return entries
            .sortedWith(compareByDescending<LogEntry> { it.timestamp ?: "" })
            .take(filter.limit.coerceAtLeast(1))
    }

    /** Newest-first raw lines, ready for a list UI. */
    fun recentLines(filter: LogFilter = LogFilter()): List<String> = recent(filter).map { it.line }

    /** Merged, source-tagged text for sharing; oldest first. */
    fun exportText(filter: LogFilter = LogFilter()): String = recent(filter)
        .asReversed()
        .joinToString("\n") { "[${it.source.label}] ${it.line}" }

    /**
     * Clear every readable log file plus its rotated segment. Live files are
     * truncated instead of unlinked so writers in other processes keep
     * appending to the same inode.
     */
    fun clear() {
        AragentLog.clearLog()
        for (source in LogSource.entries) {
            val file = source.file(filesDir, logsDir)
            runCatching {
                if (file.isFile) FileOutputStream(file, false).close()
            }
            runCatching { File(file.path + ROTATED_SUFFIX).delete() }
        }
    }

    private fun readTail(file: File): List<String> {
        if (!file.isFile) return emptyList()
        return runCatching {
            val tail = ArrayDeque<String>(TAIL_LINES)
            file.useLines { lines ->
                for (line in lines) {
                    if (tail.size == TAIL_LINES) tail.removeFirst()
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
        val TIMESTAMP_PATTERN = Regex("""^\[(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d{3})]""")
    }
}
