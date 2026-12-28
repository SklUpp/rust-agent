package dev.aragent.core.diagnostics

import java.io.File
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

/**
 * Per-process NDJSON log sink: bounded drop-oldest queue, batched writer on a
 * single daemon thread, plus [LogStorage] rotation/quota maintenance.
 *
 * All limits are constructor parameters so tests can inject tiny values; the
 * production defaults match the PR-L storage budget (2 MiB/1 MiB per stream,
 * 20 MiB total, 4 archives per stream, 20 crash files).
 */
@Suppress("LongParameterList", "TooManyFunctions")
internal class NdjsonWriter(
    logsDir: File,
    proc: DiagProc,
    procCapBytes: Long = proc.bytesCap,
    totalQuotaBytes: Long = LogStorage.DEFAULT_TOTAL_QUOTA_BYTES,
    maxArchivesPerStream: Int = LogStorage.DEFAULT_MAX_ARCHIVES,
    maxCrashFiles: Int = LogStorage.DEFAULT_MAX_CRASH_FILES,
    private val batchSize: Int = DEFAULT_BATCH_SIZE,
    private val flushIntervalMs: Long = DEFAULT_FLUSH_INTERVAL_MS,
    queueCapacity: Int = DEFAULT_QUEUE_CAPACITY,
) {
    private val procStream = proc.stream
    private val storage = LogStorage(
        logsDir = logsDir,
        proc = proc,
        procCapBytes = procCapBytes,
        totalQuotaBytes = totalQuotaBytes,
        maxArchivesPerStream = maxArchivesPerStream,
        maxCrashFiles = maxCrashFiles,
    )
    private val lock = ReentrantLock()
    private val wake = lock.newCondition()
    private val drained = lock.newCondition()
    private val capacity = queueCapacity.coerceAtLeast(1)
    private val queue = ArrayDeque<Queued>(capacity)
    private var started = false
    private var inFlight = 0
    private var flushWaiters = 0
    private var droppedCount = 0L

    private class Queued(val line: String, val urgent: Boolean)

    /** Records lost because the bounded queue was full (oldest dropped). */
    val dropped: Long
        get() = lock.withLock { droppedCount }

    /**
     * Enqueue one formatted NDJSON line without blocking. [urgent] (used for
     * ERROR/FATAL) makes the writer flush the batch immediately.
     */
    fun submit(line: String, urgent: Boolean = false) {
        lock.withLock {
            if (queue.size >= capacity) {
                queue.removeFirst()
                droppedCount++
            }
            queue.addLast(Queued(line, urgent))
            ensureStartedLocked()
            wake.signalAll()
        }
    }

    /** Starts the writer thread now (init-time retention runs on it). */
    fun start() {
        lock.withLock { ensureStartedLocked() }
    }

    private fun ensureStartedLocked() {
        if (!started) {
            started = true
            val thread = Thread(::runLoop, "diag-writer-$procStream")
            thread.isDaemon = true
            thread.start()
        }
    }

    /** Synchronously appends already-formatted lines (crash path only). */
    internal fun appendRawLines(lines: List<String>) = storage.appendBatch(lines)

    /** Blocks until queued/in-flight entries are written or [timeoutMs] elapses. */
    fun flushBlocking(timeoutMs: Long = DEFAULT_FLUSH_TIMEOUT_MS) {
        val deadline = System.nanoTime() + timeoutMs.coerceAtLeast(0L) * NANOS_PER_MILLI
        lock.withLock {
            if (!started) return
            flushWaiters++
            wake.signalAll()
            try {
                awaitDrainedLocked(deadline)
            } finally {
                flushWaiters--
            }
        }
    }

    internal fun pruneQuota() = storage.pruneQuota()

    /** Synchronously writes a crash file (crash path may not use the queue). */
    fun writeCrash(fileName: String, content: String): File? = storage.writeCrash(fileName, content)

    private fun runLoop() {
        storage.prepare()
        while (true) {
            val batch = nextBatch() ?: return
            try {
                storage.appendBatch(batch)
            } finally {
                finishBatch(batch.size)
            }
        }
    }

    private fun nextBatch(): List<String>? {
        val batch = ArrayList<String>(batchSize.coerceAtLeast(1))
        lock.withLock {
            if (!waitForWorkLocked()) return null
            val first = queue.removeFirst()
            inFlight++
            batch.add(first.line)
            var urgent = first.urgent
            val deadline = System.nanoTime() + flushIntervalMs.coerceAtLeast(0L) * NANOS_PER_MILLI
            while (batch.size < batchSize && !urgent) {
                if (queue.isNotEmpty()) {
                    val next = queue.removeFirst()
                    inFlight++
                    batch.add(next.line)
                    urgent = next.urgent
                } else if (flushWaiters > 0 || !awaitBatchWindowLocked(deadline)) {
                    break
                }
            }
        }
        return batch
    }

    private fun waitForWorkLocked(): Boolean {
        while (queue.isEmpty()) {
            try {
                wake.await()
            } catch (_: InterruptedException) {
                return false
            }
        }
        return true
    }

    private fun awaitBatchWindowLocked(deadline: Long): Boolean {
        val remaining = deadline - System.nanoTime()
        if (remaining <= 0L) return false
        return try {
            wake.awaitNanos(remaining) > 0L
        } catch (_: InterruptedException) {
            false
        }
    }

    private fun finishBatch(size: Int) {
        lock.withLock {
            inFlight -= size
            if (queue.isEmpty() && inFlight <= 0) {
                inFlight = 0
                drained.signalAll()
            }
        }
    }

    private fun awaitDrainedLocked(deadline: Long) {
        var remaining = deadline - System.nanoTime()
        while ((queue.isNotEmpty() || inFlight > 0) && remaining > 0L) {
            remaining = try {
                drained.awaitNanos(remaining)
            } catch (_: InterruptedException) {
                Thread.currentThread().interrupt()
                0L
            }
        }
    }

    companion object {
        const val DEFAULT_BATCH_SIZE = 32
        const val DEFAULT_FLUSH_INTERVAL_MS = 500L
        const val DEFAULT_QUEUE_CAPACITY = 512
        const val DEFAULT_FLUSH_TIMEOUT_MS = 5_000L
        private const val NANOS_PER_MILLI = 1_000_000L
    }
}
