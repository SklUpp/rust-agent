package dev.aragent.core.diagnostics

import java.io.File
import java.io.PrintWriter
import java.io.StringWriter
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean

private const val FLIGHT_CAPACITY = 256
private const val CRASH_FLIGHT_RECORDS = 100
private const val DEBUG_SNIPPET_MAX = 512
private const val MAX_KV_DEPTH = 8
private const val KV_REDACTED = "<redacted>"
private const val MIB_BYTES = 1024L * 1024L
private const val BOOT_BUCKET_MS = 1000L
private const val BOOT_MASK = 0xFFFFL
private const val BOOT_HEX_RADIX = 16
private const val BOOT_HEX_WIDTH = 4
private const val NANOS_PER_MILLI = 1_000_000L

/** Process that owns one diagnostics stream (`logs/current/<stream>.jsonl`). */
enum class DiagProc(val stream: String) {
    UI("ui"),
    SERVER_KT("server-kt"),
    SERVER_RS("server-rs"),
    ROUTER_SVC("router-svc");

    /** Per-stream rotation cap: 2 MiB for UI/server-rs, 1 MiB for the rest. */
    val bytesCap: Long
        get() = when (this) {
            UI, SERVER_RS -> 2L * MIB_BYTES
            SERVER_KT, ROUTER_SVC -> MIB_BYTES
        }
}

enum class DiagLevel { DEBUG, INFO, WARN, ERROR, FATAL }

private val DiagLevel.code: String
    get() = when (this) {
        DiagLevel.DEBUG -> "D"
        DiagLevel.INFO -> "I"
        DiagLevel.WARN -> "W"
        DiagLevel.ERROR -> "E"
        DiagLevel.FATAL -> "F"
    }

/**
 * Structured, per-process diagnostics facade for PR-L.
 *
 * [init] is idempotent (first call wins) and performs no disk I/O beyond
 * creating the `logs/` directory: the writer thread, storage pruning and
 * rotation start lazily on first enqueue. Logging is redacted via
 * [LogRedactor] before reaching the NDJSON stream or Logcat.
 *
 * Disk policy: INFO+ is written through a bounded drop-oldest queue batched
 * every 500 ms / 32 records (ERROR/FATAL flush immediately and first flush the
 * unflushed ring entries); DEBUG goes to disk only while
 * `System.currentTimeMillis() < verboseUntil()` (with a 512-char message
 * snippet). The in-memory [FlightRecorder] always keeps the newest 256
 * formatted records regardless of level.
 */
@Suppress("TooManyFunctions")
object DiagLog {
    private val initLock = Any()
    private val dispatchLock = Any()
    private val flight = FlightRecorder(FLIGHT_CAPACITY)

    @Volatile
    private var initialized = false

    @Volatile
    private var proc: DiagProc = DiagProc.UI

    @Volatile
    private var filesDirPath: String? = null

    @Volatile
    private var debugBuild = false

    @Volatile
    private var verboseUntilMs = 0L

    @Volatile
    private var writer: NdjsonWriter? = null

    @Volatile
    private var bootId = "0000"

    /**
     * Initialize diagnostics for [proc] under `filesDir/logs`. Idempotent:
     * later calls are ignored. Only `logs/` directory creation happens on the
     * calling thread; the writer thread is lazy.
     */
    fun init(filesDir: File, proc: DiagProc, isDebugBuild: Boolean = false) {
        synchronized(initLock) {
            if (initialized) return
            this.proc = proc
            this.filesDirPath = filesDir.absolutePath
            this.debugBuild = isDebugBuild
            val now = System.currentTimeMillis()
            val elapsed = elapsedRealtimeMs()
            bootId = (((now - elapsed) / BOOT_BUCKET_MS) and BOOT_MASK)
                .toString(BOOT_HEX_RADIX)
                .padStart(BOOT_HEX_WIDTH, '0')
            val logsDir = File(filesDir, "logs")
            runCatching { logsDir.mkdirs() }
            writer = NdjsonWriter(logsDir, proc)
            verboseUntilMs = readVerboseMarker(filesDir)
            initialized = true
            // Start the writer now (off this thread): init-time retention
            // (quota/archive/crash pruning) runs on the writer thread even
            // if this process never logs another record.
            writer?.start()
            installCrashHandler()
        }
    }

    /** Epoch millis until which DEBUG records are also written to disk; 0 = off.
     *  Block 1 (G2): also persists `logs/verbose_until` so `:server`/`:router`
     *  processes (no DataStore access) adopt the same window at init. */
    fun setVerboseUntil(epochMs: Long) {
        verboseUntilMs = epochMs.coerceAtLeast(0L)
        filesDirPath?.let { root ->
            runCatching {
                val marker = File(File(root, "logs"), "verbose_until")
                marker.writeText(verboseUntilMs.toString())
            }
        }
    }

    /** Reads the cross-process verbose marker written by the UI process. */
    private fun readVerboseMarker(filesDir: File): Long {
        val marker = File(File(filesDir, "logs"), "verbose_until")
        if (!marker.isFile) return 0L
        return runCatching { marker.readText().trim().toLongOrNull() ?: 0L }.getOrDefault(0L)
    }

    fun verboseUntil(): Long = verboseUntilMs

    fun d(module: String, event: String, message: String = "", kv: Map<String, Any?> = emptyMap()) =
        log(DiagLevel.DEBUG, module, event, message, kv)

    fun i(module: String, event: String, message: String = "", kv: Map<String, Any?> = emptyMap()) =
        log(DiagLevel.INFO, module, event, message, kv)

    fun w(
        module: String,
        event: String,
        message: String = "",
        kv: Map<String, Any?> = emptyMap(),
        throwable: Throwable? = null,
    ) = log(DiagLevel.WARN, module, event, message, kv, throwable)

    fun e(
        module: String,
        event: String,
        message: String = "",
        kv: Map<String, Any?> = emptyMap(),
        throwable: Throwable? = null,
    ) = log(DiagLevel.ERROR, module, event, message, kv, throwable)

    @Suppress("LongParameterList")
    fun log(
        level: DiagLevel,
        module: String,
        event: String,
        message: String = "",
        kv: Map<String, Any?> = emptyMap(),
        throwable: Throwable? = null,
    ) {
        if (!initialized) return
        val currentWriter = writer ?: return
        val now = System.currentTimeMillis()
        val verbose = now < verboseUntilMs
        val dir = filesDirPath
        val stack = throwable?.let { stackTrace(it) }
        // Redact once here; formatLine/mirror reuse the prepared text.
        val preparedMessage = if (level == DiagLevel.DEBUG) {
            LogRedactor.snippet(LogRedactor.redact(message, dir), DEBUG_SNIPPET_MAX)
        } else {
            LogRedactor.redact(message, dir)
        }
        val effectiveKv: Map<String, Any?> = if (stack != null) {
            val merged = LinkedHashMap<String, Any?>(kv.size + 1)
            merged.putAll(kv)
            merged["stack"] = stack
            merged
        } else {
            kv
        }
        val line = formatLine(level, module, event, preparedMessage, effectiveKv)
        dispatchToWriter(level, line, level != DiagLevel.DEBUG || verbose, currentWriter)
        mirrorToLogcat(level, module, preparedMessage, stack, verbose)
    }

    /**
     * Drains unflushed flight-recorder entries into the stream and waits for
     * the writer queue to reach disk. Blocks the calling coroutine while the
     * writer finishes; call from an IO dispatcher (exporter).
     */
    suspend fun flush() {
        if (!initialized) return
        val currentWriter = writer ?: return
        // Submit inside dispatchLock so ring order matches disk order
        // against concurrent log() dispatches (submit is non-blocking).
        synchronized(dispatchLock) {
            for (line in flight.drainUnflushed()) {
                currentWriter.submit(line, urgent = false)
            }
        }
        currentWriter.flushBlocking()
    }

    /** Drops every in-memory flight record (Clear logs semantics). */
    fun clearFlightRecorder() {
        synchronized(dispatchLock) { flight.clear() }
    }

    /**
     * Writes `logs/crashes/crash-<ts>-<proc>.json` synchronously with the
     * redacted stack trace and the newest 100 flight-recorder records.
     * Returns null when diagnostics are not initialized or the write fails.
     */
    fun crashDump(throwable: Throwable): File? {
        val currentWriter = if (initialized) writer else null
        if (currentWriter == null) return null
        val now = System.currentTimeMillis()
        val stack = stackTrace(throwable)
        // Flush unflushed ring records to the stream first (crash path may
        // do synchronous IO), then snapshot the newest records for the dump.
        val drained = synchronized(dispatchLock) { flight.drainUnflushed() }
        if (drained.isNotEmpty()) currentWriter.appendRawLines(drained)
        val flightLines = flight.snapshot(CRASH_FLIGHT_RECORDS)
        val json = buildCrashJson(now, throwable, stack, flightLines)
        return currentWriter.writeCrash("crash-$now-${proc.stream}.json", json)
    }

    /** Writes the current flight-recorder ring to [file]; returns the record count. */
    fun dumpFlightRecorderTo(file: File): Int {
        if (!initialized) return 0
        val lines = flight.snapshot(FLIGHT_CAPACITY)
        return runCatching {
            file.parentFile?.mkdirs()
            val content = if (lines.isEmpty()) "" else lines.joinToString("\n") + "\n"
            file.writeText(content, Charsets.UTF_8)
            lines.size
        }.getOrDefault(0)
    }

    /** Drop-oldest queue losses (single source for subscriber drop counters). */
    val dropped: Long
        get() = writer?.dropped ?: 0L

    private fun formatLine(
        level: DiagLevel,
        module: String,
        event: String,
        message: String,
        kv: Map<String, Any?>,
    ): String {
        val dir = filesDirPath
        return NdjsonJson.encodeLine(
            ts = System.currentTimeMillis(),
            mono = elapsedRealtimeMs(),
            boot = bootId,
            levelCode = level.code,
            procStream = proc.stream,
            module = LogRedactor.redact(module, dir),
            event = LogRedactor.redact(event, dir),
            // Already redacted by log(); do not redact twice on hot paths.
            message = message,
            kv = normalizeKv(kv, dir, 0),
        )
    }

    private fun dispatchToWriter(
        level: DiagLevel,
        line: String,
        writesDisk: Boolean,
        currentWriter: NdjsonWriter,
    ) {
        if (!writesDisk) {
            synchronized(dispatchLock) { flight.add(line) }
            return
        }
        // Submit inside dispatchLock (non-blocking queue offer): ring order
        // and disk order stay identical under concurrent log() calls, and
        // an entry is marked flushed only after its line was enqueued.
        synchronized(dispatchLock) {
            val entry = flight.add(line)
            if (level >= DiagLevel.ERROR) {
                val previous = flight.drainUnflushed() - line
                previous.forEach { currentWriter.submit(it, urgent = false) }
                currentWriter.submit(line, urgent = true)
                flight.markFlushed(entry)
            } else {
                currentWriter.submit(line, urgent = false)
                flight.markFlushed(entry)
            }
        }
    }

    private fun mirrorToLogcat(
        level: DiagLevel,
        module: String,
        message: String,
        stack: String?,
        verbose: Boolean,
    ) {
        val mirrored = when (level) {
            DiagLevel.WARN, DiagLevel.ERROR, DiagLevel.FATAL -> true
            DiagLevel.INFO -> verbose
            DiagLevel.DEBUG -> debugBuild
        }
        if (!mirrored) return
        val priority = when (level) {
            DiagLevel.DEBUG -> android.util.Log.DEBUG
            DiagLevel.INFO -> android.util.Log.INFO
            DiagLevel.WARN -> android.util.Log.WARN
            DiagLevel.ERROR, DiagLevel.FATAL -> android.util.Log.ERROR
        }
        val dir = filesDirPath
        // `message` arrives already redacted from log(); stack does not.
        val safeMessage = message
        val body = if (stack != null) {
            "$safeMessage\n${LogRedactor.redact(stack, dir)}"
        } else {
            safeMessage
        }
        try {
            android.util.Log.println(priority, logcatTag(module), body)
        } catch (_: RuntimeException) {
            // android.util.Log throws on host JVM unit tests without Robolectric.
        }
    }

    private fun logcatTag(module: String): String {
        val normalized = module.lowercase(Locale.US)
        return when {
            normalized.startsWith("scroll") -> "Aragent.Scroll"
            normalized.startsWith("jank") || normalized.startsWith("frame") -> "Aragent.Jank"
            normalized.startsWith("router") -> "Aragent.Router"
            normalized.startsWith("nativebridge") || normalized.startsWith("native") ||
                normalized.startsWith("srv") || normalized.startsWith("server") ||
                normalized == "service" ->
                if (proc == DiagProc.ROUTER_SVC) "Aragent.Router" else "Aragent.Srv"
            normalized.startsWith("engine") -> "Aragent.Engine"
            else -> "Aragent.UI"
        }
    }

    private fun buildCrashJson(
        ts: Long,
        throwable: Throwable,
        stack: String,
        flightLines: List<String>,
    ): String {
        val dir = filesDirPath
        val sb = StringBuilder()
        sb.append("{\"ts\":").append(ts)
        sb.append(",\"proc\":").append(NdjsonJson.encodeString(proc.stream))
        sb.append(",\"boot\":").append(NdjsonJson.encodeString(bootId))
        sb.append(",\"thread\":").append(NdjsonJson.encodeString(Thread.currentThread().name))
        sb.append(",\"class\":").append(NdjsonJson.encodeString(throwable.javaClass.name))
        sb.append(",\"message\":").append(NdjsonJson.encodeString(LogRedactor.redact(throwable.message ?: "", dir)))
        sb.append(",\"stack\":").append(NdjsonJson.encodeString(LogRedactor.redact(stack, dir)))
        sb.append(",\"flight\":[")
        flightLines.forEachIndexed { index, line ->
            if (index > 0) sb.append(',')
            sb.append(NdjsonJson.encodeString(LogRedactor.redact(line, dir)))
        }
        sb.append("]}")
        return sb.toString()
    }

    private fun stackTrace(throwable: Throwable): String {
        val buffer = StringWriter()
        PrintWriter(buffer).use { throwable.printStackTrace(it) }
        return buffer.toString()
    }

    private fun elapsedRealtimeMs(): Long =
        runCatching { android.os.SystemClock.elapsedRealtime() }
            .getOrElse { System.nanoTime() / NANOS_PER_MILLI }

    private fun installCrashHandler() {
        val previous = Thread.getDefaultUncaughtExceptionHandler()
        if (previous is DiagUncaughtExceptionHandler) return
        Thread.setDefaultUncaughtExceptionHandler(DiagUncaughtExceptionHandler(previous))
    }

    private class DiagUncaughtExceptionHandler(
        private val previous: Thread.UncaughtExceptionHandler?,
    ) : Thread.UncaughtExceptionHandler {
        private val handling = AtomicBoolean(false)

        override fun uncaughtException(thread: Thread, throwable: Throwable) {
            if (handling.compareAndSet(false, true)) {
                try {
                    DiagLog.crashDump(throwable)
                } catch (_: Throwable) {
                    // Never mask the original crash with a dump failure.
                }
            }
            val delegate = previous
            if (delegate != null) {
                delegate.uncaughtException(thread, throwable)
            } else {
                throw throwable
            }
        }
    }
}

private fun normalizeKv(kv: Map<String, Any?>, dir: String?, depth: Int): Map<String, Any?> {
    if (depth > MAX_KV_DEPTH) return mapOf("value" to "[truncated]")
    val out = LinkedHashMap<String, Any?>(kv.size)
    for ((key, value) in kv) {
        out[key] = if (LogRedactor.isSensitiveKey(key)) KV_REDACTED else normalizeValue(value, dir, depth + 1)
    }
    return out
}

private fun normalizeValue(value: Any?, dir: String?, depth: Int): Any? = when {
    value == null -> null
    value is String -> LogRedactor.redact(value, dir)
    value is Number || value is Boolean -> value
    value is Map<*, *> -> normalizeMapValue(value, dir, depth)
    value is List<*> -> normalizeListValue(value, dir, depth)
    else -> LogRedactor.snippet(LogRedactor.redact(value.toString(), dir), DEBUG_SNIPPET_MAX)
}

private fun normalizeMapValue(value: Map<*, *>, dir: String?, depth: Int): Any? {
    if (depth > MAX_KV_DEPTH) return "[truncated]"
    val out = LinkedHashMap<String, Any?>(value.size)
    for ((nestedKey, nestedValue) in value) {
        val key = nestedKey?.toString() ?: "null"
        out[key] = if (LogRedactor.isSensitiveKey(key)) KV_REDACTED else normalizeValue(nestedValue, dir, depth + 1)
    }
    return out
}

private fun normalizeListValue(value: List<*>, dir: String?, depth: Int): Any? =
    if (depth > MAX_KV_DEPTH) "[truncated]" else value.map { normalizeValue(it, dir, depth + 1) }
