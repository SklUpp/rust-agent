package dev.aragent.core.diagnostics

/**
 * In-memory ring of recent formatted NDJSON records kept for flight-recorder
 * flushes (ERROR/FATAL, crash dumps, exports).
 *
 * Every retained entry remembers whether it already reached the disk stream,
 * so flushing the ring emits only records that were never written (typically
 * DEBUG lines outside verbose mode) and never duplicates INFO+ lines.
 */
internal class FlightRecorder(private val capacity: Int = DEFAULT_CAPACITY) {
    class Entry internal constructor(val line: String) {
        @Volatile
        var flushed: Boolean = false
    }

    private val maxEntries = capacity.coerceAtLeast(1)
    private val lock = Any()
    private val ring = ArrayDeque<Entry>(maxEntries)

    fun add(line: String): Entry = synchronized(lock) {
        val entry = Entry(line)
        if (ring.size >= maxEntries) ring.removeFirst()
        ring.addLast(entry)
        entry
    }

    fun markFlushed(entry: Entry) {
        entry.flushed = true
    }

    /** Lines of all retained entries not yet written to disk; marks them flushed. */
    fun drainUnflushed(): List<String> = synchronized(lock) {
        val lines = ArrayList<String>()
        for (entry in ring) {
            if (!entry.flushed) {
                entry.flushed = true
                lines.add(entry.line)
            }
        }
        lines
    }

    /** Snapshot of all retained lines, oldest first. */
    fun snapshot(): List<String> = snapshot(capacity)

    /** Snapshot of the newest [limit] retained lines, oldest first. */
    fun snapshot(limit: Int): List<String> = synchronized(lock) {
        if (limit <= 0 || ring.isEmpty()) return emptyList()
        if (limit >= ring.size) return ring.map { it.line }
        val start = ring.size - limit
        val lines = ArrayList<String>(limit)
        var index = 0
        for (entry in ring) {
            if (index >= start) lines.add(entry.line)
            index++
        }
        lines
    }

    fun size(): Int = synchronized(lock) { ring.size }

    fun clear() = synchronized(lock) { ring.clear() }

    companion object {
        const val DEFAULT_CAPACITY = 256
    }
}
