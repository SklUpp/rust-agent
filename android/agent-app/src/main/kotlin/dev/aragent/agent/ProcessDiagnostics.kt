@file:Suppress("TooGenericExceptionCaught", "TooManyFunctions")

package dev.aragent.agent

import android.annotation.TargetApi
import android.app.Activity
import android.app.ActivityManager
import android.app.Application
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.Process
import android.os.SystemClock
import dev.aragent.core.diagnostics.DiagLog
import dev.aragent.core.diagnostics.LogRedactor
import dev.aragent.core.json.longOrNull
import dev.aragent.core.json.stringOrNull
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

private const val WATCHDOG_THREAD = "diag-watchdog"
private const val PING_INTERVAL_MS = 2_000L
private const val MAIN_STALL_THRESHOLD_MS = 2_500L
/** Gap between watchdog checks beyond which the process itself
 *  was frozen (watchdog starved too) — rebase, never dump. */
private const val MAIN_STALL_FREEZE_GAP_MS = 6_000L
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
    private val stallTracker = MainStallTracker()

    @Volatile
    private var watchdogHandler: Handler? = null

    @Volatile
    private var watchdogRunnable: Runnable? = null

    /** Whether the 2s ticker may re-post itself; cleared by
     *  [pauseWatchdog] so an in-flight tick stops the chain, set by
     *  [resumeWatchdog]/[startWatchdog]. */
    @Volatile
    private var watchdogActive: Boolean = false

    @Volatile
    private var appContext: Context? = null

    fun start(context: Context) {
        val app = context.applicationContext
        if (!isMainProcess(app)) return
        if (!started.compareAndSet(false, true)) return
        appContext = app
        val filesDir = app.filesDir
        if (app is Application) {
            registerForegroundTracking(app)
        } else {
            stallTracker.onForeground(SystemClock.elapsedRealtime())
        }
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
                    exitFileName(timestamp, pid),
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

    private fun registerForegroundTracking(app: Application) {
        app.registerActivityLifecycleCallbacks(
            object : Application.ActivityLifecycleCallbacks {
                private var startedCount = 0

                override fun onActivityStarted(activity: Activity) {
                    startedCount++
                    stallTracker.onForeground(SystemClock.elapsedRealtime())
                    resumeWatchdog()
                }

                override fun onActivityStopped(activity: Activity) {
                    if (startedCount > 0) startedCount--
                    if (startedCount == 0) {
                        stallTracker.onBackground()
                        pauseWatchdog()
                    }
                }

                override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) = Unit

                override fun onActivityResumed(activity: Activity) = Unit

                override fun onActivityPaused(activity: Activity) = Unit

                override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit

                override fun onActivityDestroyed(activity: Activity) = Unit
            },
        )
    }

    private fun startWatchdog(filesDir: File) {
        val mainHandler = Handler(Looper.getMainLooper())
        val watchdogThread = HandlerThread(WATCHDOG_THREAD).apply { start() }
        val handler = Handler(watchdogThread.looper)
        val runnable = object : Runnable {
            override fun run() {
                val now = SystemClock.elapsedRealtime()
                stallTracker.stalledMs(now)?.let { stalledForMs ->
                    dumpMainThreadStack(filesDir, stalledForMs)
                }
                if (pingPending.compareAndSet(false, true)) {
                    mainHandler.post {
                        stallTracker.onPong(SystemClock.elapsedRealtime())
                        pingPending.set(false)
                    }
                }
                if (watchdogActive) {
                    handler.postDelayed(this, PING_INTERVAL_MS)
                }
            }
        }
        watchdogHandler = handler
        watchdogRunnable = runnable
        watchdogActive = true
        handler.postDelayed(runnable, PING_INTERVAL_MS)
    }

    /** Stops the 2s watchdog ticker while the app is backgrounded (the
     *  stall tracker ignores background pings anyway, so the wakeups
     *  were pure cost). Re-posted by [resumeWatchdog] on foreground. */
    private fun pauseWatchdog() {
        watchdogActive = false
        val handler = watchdogHandler ?: return
        val runnable = watchdogRunnable ?: return
        handler.removeCallbacks(runnable)
    }

    /** Resumes the watchdog ticker on foreground (idempotent: clears
     *  any pending tick before re-posting). No-op before [startWatchdog]. */
    private fun resumeWatchdog() {
        val handler = watchdogHandler ?: return
        val runnable = watchdogRunnable ?: return
        watchdogActive = true
        handler.removeCallbacks(runnable)
        handler.postDelayed(runnable, PING_INTERVAL_MS)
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
        val name = anrDumpFileName(now, Process.myPid())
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

internal class MainStallTracker {
    private var foreground = false
    private var lastPongMs = 0L
    private var lastCheckMs = 0L
    private var reported = false

    @Synchronized
    fun onForeground(nowMs: Long) {
        foreground = true
        lastPongMs = nowMs
        reported = false
    }

    @Synchronized
    fun onBackground() {
        foreground = false
        reported = false
    }

    @Synchronized
    fun onPong(nowMs: Long) {
        lastPongMs = nowMs
    }

    /** Stall duration in ms when a dump is due, else null. While paused
     *  (no started activity: backgrounded or frozen) it reports nothing and
     *  re-bases the pong clock so elapsedRealtime jumps are not counted. */
    @Synchronized
    fun stalledMs(nowMs: Long): Long? {
        // Foreground freeze residual: a check gap far beyond the
        // pong cadence means the whole process (watchdog included)
        // was frozen; rebase the pong clock on thaw instead of
        // reporting frozen wall time as a main-thread stall.
        if (foreground && lastCheckMs != 0L &&
            nowMs - lastCheckMs > MAIN_STALL_FREEZE_GAP_MS
        ) {
            lastPongMs = nowMs
            reported = false
        }
        lastCheckMs = nowMs
        if (!foreground) {
            lastPongMs = nowMs
            reported = false
        }
        val stalledForMs = nowMs - lastPongMs
        return when {
            !foreground -> null
            stalledForMs <= MAIN_STALL_THRESHOLD_MS -> {
                reported = false
                null
            }
            reported -> null
            else -> {
                reported = true
                stalledForMs
            }
        }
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

internal fun exitFileName(timestamp: Long, pid: Int): String = "exit-$timestamp-$pid.json"

internal fun anrDumpFileName(now: Long, pid: Int): String = "anr-$now-$pid-ui.txt"

internal data class ExitRecord(
    val ts: Long?,
    val pid: Long?,
    val reason: Int?,
    val status: Int?,
    val description: String,
)

internal fun parseExitRecord(text: String): ExitRecord? {
    val obj = (runCatching { Json.parseToJsonElement(text) }.getOrNull() as? JsonObject) ?: return null
    return ExitRecord(
        ts = obj.longOrNull("ts"),
        pid = obj.longOrNull("pid"),
        reason = obj.longOrNull("reason")?.toInt(),
        status = obj.longOrNull("status")?.toInt(),
        description = obj.stringOrNull("description").orEmpty(),
    )
}

private fun readExitRecord(file: File): ExitRecord? {
    val text = runCatching { file.readText() }.getOrNull() ?: return null
    return parseExitRecord(text)
}

@TargetApi(Build.VERSION_CODES.R)
private fun pruneNonCrashExitFiles(crashesDir: File) {
    crashesDir.listFiles { file ->
        file.isFile && file.name.startsWith("exit-") && file.name.endsWith(".json")
    }?.forEach { file ->
        val record = readExitRecord(file) ?: return@forEach
        val reason = record.reason
        val status = record.status
        if (reason != null && status != null && !isCrashExit(reason, status, record.description)) {
            runCatching { file.delete() }
        }
    }
}

private fun existingExitKeys(crashesDir: File): MutableSet<String> {
    val seen = mutableSetOf<String>()
    crashesDir.listFiles { file ->
        file.isFile && file.name.startsWith("exit-") && file.name.endsWith(".json")
    }?.forEach { file ->
        val record = readExitRecord(file) ?: return@forEach
        val ts = record.ts
        val pid = record.pid
        if (ts != null && pid != null) seen.add("$ts:$pid")
    }
    return seen
}

private fun writeCrashFile(crashesDir: File, name: String, content: String, filesDir: File) {
    runCatching {
        crashesDir.mkdirs()
        val redacted = LogRedactor.redact(content, filesDir.absolutePath)
        val target = File(crashesDir, name)
        val temp = File(crashesDir, "$name.tmp")
        temp.writeText(redacted, Charsets.UTF_8)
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
