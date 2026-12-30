package dev.aragent.agent

import android.app.Activity
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.view.FrameMetrics
import android.view.Window
import dev.aragent.core.diagnostics.DiagLog
import java.util.concurrent.atomic.AtomicBoolean

private const val FALLBACK_BUDGET_MS = 16.7
private const val MILLIS_PER_SECOND = 1000.0
private const val JANK_BUDGET_MULTIPLIER = 2.0
private const val JANK_LOG_INTERVAL_MS = 500L
private const val ROLLUP_WINDOW_MS = 5_000L
private const val NANOS_PER_MILLI = 1_000_000.0
internal const val MAX_VALID_FRAME_DURATION_NS = 60_000_000_000L

/** A frame duration is plausible only when positive, below the 60s cap, and not a sentinel. */
internal fun isValidFrameDurationNs(durationNs: Long): Boolean =
    durationNs > 0L &&
        durationNs != Long.MAX_VALUE &&
        durationNs <= MAX_VALID_FRAME_DURATION_NS

/**
 * Per-frame jank telemetry on the activity window (API 24+).
 *
 * A frame is janky when [FrameMetrics.TOTAL_DURATION] exceeds twice the
 * display frame budget (derived from the current refresh rate). Jank
 * events are rate-limited to one log per 500 ms; per-5-second windows
 * additionally emit a single rollup so a sustained stall cannot flood
 * the log. [currentPhase] is updated by the chat screen through a
 * side effect keyed on streaming/IME/expansion state, never per pixel.
 */
object FrameMetricsMonitor {
    @Volatile
    var currentPhase: String = "idle"

    private val attached = AtomicBoolean(false)

    @Volatile
    private var window: Window? = null

    @Volatile
    private var listener: Window.OnFrameMetricsAvailableListener? = null

    @Volatile
    private var handlerThread: HandlerThread? = null

    @Synchronized
    fun attach(activity: Activity) {
        if (!attached.compareAndSet(false, true)) return
        val targetWindow = activity.window
        val budgetMs = frameBudgetMs(activity)
        val thread = HandlerThread("frame-metrics").apply { start() }
        val tracker = FrameJankTracker(budgetMs)
        val frameListener = Window.OnFrameMetricsAvailableListener { _, metrics, _ ->
            tracker.onFrame(metrics.getMetric(FrameMetrics.TOTAL_DURATION), SystemClock.elapsedRealtime())
        }
        runCatching {
            targetWindow.addOnFrameMetricsAvailableListener(frameListener, Handler(thread.looper))
            window = targetWindow
            listener = frameListener
            handlerThread = thread
        }.onFailure { error ->
            runCatching { thread.quitSafely() }
            attached.set(false)
            DiagLog.w(
                "jank",
                "frame_metrics_attach_failed",
                "addOnFrameMetricsAvailableListener failed",
                mapOf("err" to error.javaClass.simpleName),
                error,
            )
        }
    }

    @Synchronized
    fun detach() {
        if (!attached.compareAndSet(true, false)) return
        val targetWindow = window
        val frameListener = listener
        if (targetWindow != null && frameListener != null) {
            runCatching { targetWindow.removeOnFrameMetricsAvailableListener(frameListener) }
        }
        window = null
        listener = null
        handlerThread?.let { thread -> runCatching { thread.quitSafely() } }
        handlerThread = null
    }

    private fun frameBudgetMs(activity: Activity): Double {
        val rate = refreshRateOf(activity)
        return if (rate != null && rate > 0f) MILLIS_PER_SECOND / rate else FALLBACK_BUDGET_MS
    }

    private fun refreshRateOf(activity: Activity): Float? {
        val rate = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            runCatching { activity.display?.refreshRate }.getOrNull()
        } else {
            @Suppress("DEPRECATION")
            runCatching { activity.windowManager.defaultDisplay.refreshRate }.getOrNull()
        }
        return rate?.takeIf { it > 0f }
    }
}

internal class FrameJankTracker(private val budgetMs: Double) {
    private var lastLogMs = 0L
    internal var windowStartMs = 0L
    internal var windowJankCount = 0
    private var windowMaxMs = 0.0

    fun onFrame(totalDurationNanos: Long, nowMs: Long) {
        if (isValidFrameDurationNs(totalDurationNanos)) {
            val durationMs = totalDurationNanos / NANOS_PER_MILLI
            if (windowStartMs == 0L) windowStartMs = nowMs
            rollupIfWindowElapsed(nowMs)
            if (durationMs > JANK_BUDGET_MULTIPLIER * budgetMs) {
                windowJankCount++
                if (durationMs > windowMaxMs) windowMaxMs = durationMs
                if (lastLogMs == 0L || nowMs - lastLogMs >= JANK_LOG_INTERVAL_MS) {
                    lastLogMs = nowMs
                    DiagLog.w(
                        "jank",
                        "frame_slow",
                        "frame over 2x budget",
                        mapOf(
                            "durMs" to durationMs,
                            "budgetMs" to budgetMs,
                            "phase" to FrameMetricsMonitor.currentPhase,
                        ),
                    )
                }
            }
        }
    }

    private fun rollupIfWindowElapsed(nowMs: Long) {
        if (nowMs - windowStartMs < ROLLUP_WINDOW_MS) return
        if (windowJankCount > 0) {
            DiagLog.w(
                "jank",
                "frame_jank_rollup",
                "jank frames in ${ROLLUP_WINDOW_MS}ms window",
                mapOf(
                    "count" to windowJankCount,
                    "windowMs" to (nowMs - windowStartMs),
                    "maxDurMs" to windowMaxMs,
                    "budgetMs" to budgetMs,
                    "phase" to FrameMetricsMonitor.currentPhase,
                ),
            )
        }
        windowStartMs = nowMs
        windowJankCount = 0
        windowMaxMs = 0.0
    }
}
