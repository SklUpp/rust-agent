@file:Suppress("TooGenericExceptionCaught", "TooManyFunctions")

package dev.aragent.agent

import android.annotation.TargetApi
import android.app.ActivityManager
import android.app.Application
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.Process
import android.os.SystemClock
import dev.aragent.core.diagnostics.DiagLog
import dev.aragent.core.diagnostics.LogRedactor
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

private const val WATCHDOG_THREAD = "diag-watchdog"
private const val PING_INTERVAL_MS = 2_000L
private const val MAIN_STALL_THRESHOLD_MS = 2_500L
private const val EXIT_REASON_LIMIT = 10
private const val MAX_CRASH_FILES = 20
private const val SWIPE_UP_CLEAN_MARKER = "SwipeUpClean"
private const val EXIT_STATUS_SIGKILL = 9
private const val MEMORY_LIMITER_MARKER = "MemoryLimiter"
// Exit reasons added in SDK 37.2 (compileSdk here is 37.1, so the
// ApplicationExitInfo constants do not exist yet).
private const val REASON_MEMORY_LIMITER = 17
private const val REASON_ANOMALY = 18

/**
 * UI-process memory, ANR and process-exit telemetry.
 *
 * [start] is idempotent and only active in the main (`ui`) process; it
 * spawns short-lived IO workers for the initial PSS sample and historical
 * exit reasons, plus a lightweight main-thread stall watchdog. No disk or
 * ActivityManager work runs on the main thread.
 */
object ProcessDiagnostics {
    private val started = AtomicBoolean(false)
    private val sampling = AtomicBoolean(false)
    private val pingPending = AtomicBoolean(false)

    @Volatile
    private var appContext: Context? = null

    @Volatile
    private var lastMainPongMs = 0L

    @Volatile
    private var mainStallReported = false

    fun start(context: Context) {
        val app = context.applicationContext
        if (!isMainProcess(app)) return
        if (!started.compareAndSet(false, true)) return
        appContext = app
        val filesDir = app.filesDir
        Thread(
            { loadExitReasonsSafe(app, filesDir) },
            "diag-exit-reasons",
        ).apply {
            isDaemon = true
            start()
        }
        samplePssAsync(app, "start")
        startWatchdog(filesDir)
    }

    fun onTrimMemory(level: Int) {
        val app = appContext ?: return
        DiagLog.i("memory", "trim_memory", "onTrimMemory", mapOf("level" to level))
        samplePssAsync(app, "trim_memory")
    }

    /** PSS in KiB for the `ui`, `server` and `router` processes that are
     *  currently alive. Blocking; call on an IO thread. */
    internal fun samplePssKb(context: Context): Map<String, Int> {
        val app = context.applicationContext
        val activityManager = app.getSystemService(ActivityManager::class.java) ?: return emptyMap()
        val procs = runCatching { activityManager.runningAppProcesses.orEmpty() }
            .getOrElse { error ->
                DiagLog.w(
                    "memory",
                    "running_processes_read_failed",
                    "runningAppProcesses read failed",
                    mapOf("err" to error.javaClass.simpleName),
                    error,
                )
                emptyList()
            }
        val targets = pssTargets(app, procs)
        return if (targets.isEmpty()) {
            emptyMap()
        } else {
            runCatching {
                val infos = activityManager.getProcessMemoryInfo(targets.map { it.third }.toIntArray())
                targets.mapIndexedNotNull { index, target ->
                    infos.getOrNull(index)?.let { target.first to it.totalPss }
                }.toMap()
            }.getOrElse { error ->
                DiagLog.w(
                    "memory",
                    "pss_read_failed",
                    "getProcessMemoryInfo failed",
                    mapOf("err" to error.javaClass.simpleName),
                    error,
                )
                emptyMap()
            }
        }
    }

    private fun pssTargets(
        app: Context,
        procs: List<ActivityManager.RunningAppProcessInfo>,
    ): List<Triple<String, String, Int>> = listOf(
        "ui" to app.packageName,
        "server" to "${app.packageName}:server",
        "router" to "${app.packageName}:router",
    ).mapNotNull { (label, processName) ->
        val pid = if (processName == app.packageName) {
            Process.myPid()
        } else {
            procs.firstOrNull { it.processName == processName }?.pid
        }
        if (pid != null && pid > 0) Triple(label, processName, pid) else null
    }

    private fun samplePssAsync(context: Context, reason: String) {
        if (!sampling.compareAndSet(false, true)) return
        Thread(
            {
                try {
                    val pssKb = samplePssKb(context)
                    if (pssKb.isNotEmpty()) {
                        DiagLog.i(
                            "memory",
                            "pss_sample",
                            "process pss",
                            mapOf(
                                "reason" to reason,
                                "pssKb" to pssKb,
                                "totalKb" to pssKb.values.sum(),
                            ),
                        )
                    }
                } catch (error: Throwable) {
                    DiagLog.w(
                        "memory",
                        "pss_sample_failed",
                        "pss sample failed",
                        mapOf("reason" to reason, "err" to error.javaClass.simpleName),
                        error,
                    )
                } finally {
                    sampling.set(false)
                }
            },
            "diag-pss",
        ).apply {
            isDaemon = true
            start()
        }
    }

    private fun loadExitReasonsSafe(context: Context, filesDir: File) {
        try {
            loadExitReasons(context, filesDir)
        } catch (error: Throwable) {
            DiagLog.w(
                "memory",
                "exit_reasons_failed",
                "historical exit reasons failed",
                mapOf("err" to error.javaClass.simpleName),
                error,
            )
        }
    }

    @TargetApi(Build.VERSION_CODES.R)
    private fun loadExitReasons(context: Context, filesDir: File) {
        val crashesDir = File(filesDir, "logs/crashes")
        val reasons = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            pruneNonCrashExitFiles(crashesDir)
            readHistoricalExitReasons(context)
        } else {
            emptyList()
        }
        val seen = existingExitKeys(crashesDir)
        reasons.forEach { info ->
            val timestamp = info.timestamp
            val pid = info.pid
            if (!isCrashExit(info.reason, info.status, info.description.orEmpty())) {
                return@forEach
            }
            if (seen.add("$timestamp:$pid")) {
                writeCrashFile(
                    crashesDir,
                    "exit-$timestamp.json",
                    buildExitPayload(info),
                    filesDir,
                )
            }
        }
        pruneCrashes(crashesDir)
    }

    @TargetApi(Build.VERSION_CODES.R)
    private fun readHistoricalExitReasons(context: Context): List<ApplicationExitInfo> {
        val activityManager = context.getSystemService(ActivityManager::class.java)
            ?: return emptyList()
        return runCatching {
            activityManager.getHistoricalProcessExitReasons(
                context.packageName,
                0,
                EXIT_REASON_LIMIT,
            )
        }.getOrElse { error ->
            DiagLog.w(
                "memory",
                "exit_reasons_read_failed",
                "getHistoricalProcessExitReasons failed",
                mapOf("err" to error.javaClass.simpleName),
                error,
            )
            emptyList()
        }
    }

    private fun startWatchdog(filesDir: File) {
        val mainHandler = Handler(Looper.getMainLooper())
        val watchdogThread = HandlerThread(WATCHDOG_THREAD).apply { start() }
        val watchdogHandler = Handler(watchdogThread.looper)
        lastMainPongMs = SystemClock.elapsedRealtime()
        mainStallReported = false
        val runnable = object : Runnable {
            override fun run() {
                val now = SystemClock.elapsedRealtime()
                val stalledForMs = now - lastMainPongMs
                if (stalledForMs > MAIN_STALL_THRESHOLD_MS) {
                    if (!mainStallReported) {
                        mainStallReported = true
                        dumpMainThreadStack(filesDir, stalledForMs)
                    }
                } else if (mainStallReported) {
                    mainStallReported = false
                }
                if (pingPending.compareAndSet(false, true)) {
                    mainHandler.post {
                        lastMainPongMs = SystemClock.elapsedRealtime()
                        pingPending.set(false)
                    }
                }
                watchdogHandler.postDelayed(this, PING_INTERVAL_MS)
            }
        }
        watchdogHandler.postDelayed(runnable, PING_INTERVAL_MS)
    }

    private fun dumpMainThreadStack(filesDir: File, stalledForMs: Long) {
        val now = System.currentTimeMillis()
        val stack = Looper.getMainLooper().thread.stackTrace.joinToString("\n") { "at $it" }
        val text = buildString {
            appendLine("ts=$now")
            appendLine("stalledMs=$stalledForMs")
            appendLine("main thread stack:")
            appendLine(stack)
        }
        val crashesDir = File(filesDir, "logs/crashes")
        val name = "anr-$now-ui.txt"
        writeCrashFile(crashesDir, name, text, filesDir)
        pruneCrashes(crashesDir)
        DiagLog.w(
            "jank",
            "main_thread_stall",
            "main thread stalled over ${MAIN_STALL_THRESHOLD_MS}ms",
            mapOf("stalledMs" to stalledForMs, "file" to name),
        )
    }
}

private fun isMainProcess(context: Context): Boolean {
    val current = currentProcessName(context) ?: return false
    return current == context.packageName
}

private fun currentProcessName(context: Context): String? =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
        // Empty name (rare IPC failure) falls through to the process list.
        Application.getProcessName()?.takeIf { it.isNotEmpty() } ?: mainProcessName(context)
    } else {
        mainProcessName(context)
    }

private fun mainProcessName(context: Context): String? {
    val activityManager = context.getSystemService(ActivityManager::class.java)
    val myPid = Process.myPid()
    return activityManager?.runningAppProcesses?.firstOrNull { it.pid == myPid }?.processName
}

@TargetApi(Build.VERSION_CODES.R)
private fun buildExitPayload(info: ApplicationExitInfo): String = buildJsonObject {
    put("ts", info.timestamp)
    put("pid", info.pid)
    put("process", info.processName.orEmpty())
    put("reason", info.reason)
    put("reasonName", exitReasonName(info.reason))
    put("status", info.status)
    put("importance", info.importance)
    put("description", info.description.orEmpty())
    put("pssKb", info.pss)
    put("rssKb", info.rss)
    put("realUid", info.realUid)
}.toString()

/** True only for system-recorded fatal exits: an allowlisted fatal reason
 *  (or SIGKILL / MemoryLimiter fallback), and no OEM recents-swipe or
 *  user-stop marker. Status is not required to be non-zero: LMK and
 *  freezer kills can report status 0. */
@TargetApi(Build.VERSION_CODES.R)
internal fun isCrashExit(reason: Int, status: Int, description: String): Boolean =
    !description.contains(SWIPE_UP_CLEAN_MARKER, ignoreCase = true) &&
        when (reason) {
            ApplicationExitInfo.REASON_CRASH,
            ApplicationExitInfo.REASON_CRASH_NATIVE,
            ApplicationExitInfo.REASON_ANR,
            ApplicationExitInfo.REASON_LOW_MEMORY,
            ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE,
            ApplicationExitInfo.REASON_FREEZER,
            REASON_MEMORY_LIMITER,
            REASON_ANOMALY -> true
            ApplicationExitInfo.REASON_SIGNALED -> status == EXIT_STATUS_SIGKILL
            ApplicationExitInfo.REASON_OTHER ->
                description.contains(MEMORY_LIMITER_MARKER, ignoreCase = true)
            // REASON_USER_REQUESTED / REASON_USER_STOPPED and every other
            // reason are intentional or non-fatal.
            else -> false
        }

@TargetApi(Build.VERSION_CODES.R)
private fun pruneNonCrashExitFiles(crashesDir: File) {
    crashesDir.listFiles { file ->
        file.isFile && file.name.startsWith("exit-") && file.name.endsWith(".json")
    }?.forEach { file ->
        val text = runCatching { file.readText() }.getOrNull() ?: return@forEach
        val reason = extractJsonLong(text, "reason")?.toInt()
        val status = extractJsonLong(text, "status")?.toInt()
        if (reason != null && status != null) {
            val description = extractJsonString(text, "description").orEmpty()
            if (!isCrashExit(reason, status, description)) {
                runCatching { file.delete() }
            }
        }
    }
}

private fun existingExitKeys(crashesDir: File): MutableSet<String> {
    val seen = mutableSetOf<String>()
    crashesDir.listFiles { file ->
        file.isFile && file.name.startsWith("exit-") && file.name.endsWith(".json")
    }?.forEach { file ->
        val text = runCatching { file.readText() }.getOrNull() ?: return@forEach
        val ts = extractJsonLong(text, "ts")
        val pid = extractJsonLong(text, "pid")
        if (ts != null && pid != null) seen.add("$ts:$pid")
    }
    return seen
}

private fun extractJsonLong(text: String, key: String): Long? {
    val marker = "\"$key\":"
    val index = text.indexOf(marker)
    return if (index < 0) {
        null
    } else {
        var end = index + marker.length
        val start = end
        if (end < text.length && text[end] == '-') end++
        while (end < text.length && text[end].isDigit()) end++
        text.substring(start, end).toLongOrNull()
    }
}

private fun extractJsonString(text: String, key: String): String? {
    val marker = "\"$key\":\""
    val start = text.indexOf(marker)
    var result: String? = null
    if (start >= 0) {
        val out = StringBuilder()
        var index = start + marker.length
        var done = false
        while (index < text.length && !done) {
            val ch = text[index]
            if (ch == '"') {
                result = out.toString()
                done = true
            } else if (ch == '\\' && index + 1 < text.length) {
                out.append(
                    when (val escaped = text[index + 1]) {
                        'n' -> '\n'
                        'r' -> '\r'
                        't' -> '\t'
                        'b' -> '\b'
                        'f' -> '\u000C'
                        else -> escaped
                    },
                )
                index += 2
            } else {
                out.append(ch)
                index++
            }
        }
    }
    return result
}

private fun writeCrashFile(crashesDir: File, name: String, content: String, filesDir: File) {
    runCatching {
        crashesDir.mkdirs()
        val redacted = LogRedactor.redact(content, filesDir.absolutePath)
        val target = File(crashesDir, name)
        val temp = File(crashesDir, "$name.tmp")
        temp.writeText(redacted, Charsets.UTF_8)
        if (target.exists()) target.delete()
        if (!temp.renameTo(target)) {
            target.writeText(redacted, Charsets.UTF_8)
            temp.delete()
        }
    }.onFailure { error ->
        DiagLog.w(
            "memory",
            "crash_file_write_failed",
            "failed to write crash file",
            mapOf("name" to name, "err" to error.javaClass.simpleName),
            error,
        )
    }
}

private fun pruneCrashes(crashesDir: File) {
    runCatching {
        val files = crashesDir.listFiles { file -> file.isFile }?.toList().orEmpty()
        if (files.size <= MAX_CRASH_FILES) return@runCatching
        files.sortedWith(
            compareBy<File>({ it.lastModified() }, { it.name }),
        ).dropLast(MAX_CRASH_FILES).forEach { it.delete() }
    }
}

@TargetApi(Build.VERSION_CODES.R)
@Suppress("CyclomaticComplexMethod")
internal fun exitReasonName(reason: Int): String = when (reason) {
    ApplicationExitInfo.REASON_UNKNOWN -> "REASON_UNKNOWN"
    ApplicationExitInfo.REASON_EXIT_SELF -> "REASON_EXIT_SELF"
    ApplicationExitInfo.REASON_SIGNALED -> "REASON_SIGNALED"
    ApplicationExitInfo.REASON_LOW_MEMORY -> "REASON_LOW_MEMORY"
    ApplicationExitInfo.REASON_CRASH -> "REASON_CRASH"
    ApplicationExitInfo.REASON_DEPENDENCY_DIED -> "REASON_DEPENDENCY_DIED"
    ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE -> "REASON_EXCESSIVE_RESOURCE_USAGE"
    ApplicationExitInfo.REASON_USER_REQUESTED -> "REASON_USER_REQUESTED"
    ApplicationExitInfo.REASON_USER_STOPPED -> "REASON_USER_STOPPED"
    ApplicationExitInfo.REASON_INITIALIZATION_FAILURE -> "REASON_INITIALIZATION_FAILURE"
    ApplicationExitInfo.REASON_PERMISSION_CHANGE -> "REASON_PERMISSION_CHANGE"
    ApplicationExitInfo.REASON_PACKAGE_STATE_CHANGE -> "REASON_PACKAGE_STATE_CHANGE"
    ApplicationExitInfo.REASON_PACKAGE_UPDATED -> "REASON_PACKAGE_UPDATED"
    ApplicationExitInfo.REASON_OTHER -> "REASON_OTHER"
    ApplicationExitInfo.REASON_FREEZER -> "REASON_FREEZER"
    ApplicationExitInfo.REASON_CRASH_NATIVE -> "REASON_CRASH_NATIVE"
    ApplicationExitInfo.REASON_ANR -> "REASON_ANR"
    REASON_MEMORY_LIMITER -> "REASON_MEMORY_LIMITER"
    REASON_ANOMALY -> "REASON_ANOMALY"
    else -> "REASON_$reason"
}
